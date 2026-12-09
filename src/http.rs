//! Clientes HTTPS sin librerías TLS propias: WinHTTP (vía simple) y el `curl.exe` que trae Windows (truco 1).

use std::ffi::c_void;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;

use windows::Win32::Networking::WinHttp::*;
use windows::core::{HSTRING, PCWSTR, w};

/// 2700chess rechaza los User-Agent genéricos.
pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/141.0.0.0 Safari/537.36";

/// Forma común de los clientes HTTP, para probar uno tras otro.
pub type Getter = fn(&str) -> Result<Response, String>;

pub struct Response {
    pub status: u32,
    pub body: Vec<u8>,
}

struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn check(handle: *mut c_void, what: &str) -> Result<Handle, String> {
    if handle.is_null() {
        Err(format!("{what}: {}", windows::core::Error::from_thread()))
    } else {
        Ok(Handle(handle))
    }
}

pub fn get(url: &str) -> Result<Response, String> {
    let rest = url.strip_prefix("https://").ok_or("solo se admite https")?;
    let (host, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };

    unsafe {
        let session = check(
            WinHttpOpen(
                &HSTRING::from(USER_AGENT),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            ),
            "WinHttpOpen",
        )?;
        let _ = WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 30_000);
        let decompression = (WINHTTP_DECOMPRESSION_FLAG_GZIP | WINHTTP_DECOMPRESSION_FLAG_DEFLATE).to_ne_bytes();
        let _ = WinHttpSetOption(Some(session.0), WINHTTP_OPTION_DECOMPRESSION, Some(&decompression));

        let connect = check(
            WinHttpConnect(session.0, &HSTRING::from(host), INTERNET_DEFAULT_HTTPS_PORT, 0),
            "WinHttpConnect",
        )?;
        let request = check(
            WinHttpOpenRequest(
                connect.0,
                w!("GET"),
                &HSTRING::from(path),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            ),
            "WinHttpOpenRequest",
        )?;

        let headers: Vec<u16> = "Accept: text/html,application/json,image/png\r\nAccept-Language: en-US,en;q=0.9"
            .encode_utf16()
            .collect();
        WinHttpSendRequest(request.0, Some(&headers), None, 0, 0, 0).map_err(|e| format!("envío: {e}"))?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(|e| format!("respuesta: {e}"))?;

        let mut status: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut c_void),
            &mut size,
            std::ptr::null_mut(),
        )
        .map_err(|e| format!("cabeceras: {e}"))?;

        let mut body = Vec::new();
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let mut read = 0u32;
            WinHttpReadData(request.0, buffer.as_mut_ptr() as *mut c_void, buffer.len() as u32, &mut read)
                .map_err(|e| format!("lectura: {e}"))?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&buffer[..read as usize]);
        }
        Ok(Response { status, body })
    }
}

/// Truco 1: Cloudflare da 403 a WinHTTP, WinINet, .NET y rustls, pero deja pasar al `curl.exe`
/// de Windows (incluido desde Windows 10 1803). No añade nada al ejecutable; cuesta ~0,6 s por petición.
pub fn get_curl(url: &str) -> Result<Response, String> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| r"C:\Windows".into());
    let curl = root.join("System32").join("curl.exe");
    if !curl.exists() {
        return Err("curl.exe no está disponible".into());
    }
    let output = Command::new(curl)
        .args(["-s", "--compressed", "--max-time", "30", "-A", USER_AGENT])
        .args(["-H", "Accept-Language: en-US,en;q=0.9", "-w", "\n%{http_code}", url])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("curl.exe: {e}"))?;
    // La salida es el cuerpo seguido de «\n<código HTTP>».
    let mut body = output.stdout;
    let cut = body.iter().rposition(|b| *b == b'\n').ok_or("curl.exe: respuesta vacía")?;
    let status = String::from_utf8_lossy(&body[cut + 1..]).trim().parse().unwrap_or(0);
    body.truncate(cut);
    if status == 0 {
        return Err(format!("curl.exe: código {}", output.status.code().unwrap_or(-1)));
    }
    Ok(Response { status, body })
}

/// Truco 2: `Invoke-WebRequest` de PowerShell 5.1 (.NET Framework), que viene con todas las versiones
/// de Windows. Arrancar PowerShell cuesta ~1 s por petición. La URL va por variable de entorno para no
/// tener que escaparla dentro del script.
pub fn get_powershell(url: &str) -> Result<Response, String> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const SCRIPT: &str = "$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
try {
  $r = Invoke-WebRequest -UseBasicParsing -UserAgent $env:CHESS_UA -Uri $env:CHESS_URL
  $status = [int]$r.StatusCode; $body = $r.Content
} catch {
  $status = [int]$_.Exception.Response.StatusCode; $body = ''
}
[Console]::Out.Write(\"$status`n\"); [Console]::Out.Write($body)";
    let output = Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", SCRIPT])
        .env("CHESS_URL", url)
        .env("CHESS_UA", USER_AGENT)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("powershell.exe: {e}"))?;
    // La salida es «<código HTTP>\n» seguido del cuerpo.
    let stdout = output.stdout;
    let cut = stdout.iter().position(|b| *b == b'\n').ok_or("powershell.exe: respuesta vacía")?;
    let status = String::from_utf8_lossy(&stdout[..cut]).trim().parse().unwrap_or(0);
    if status == 0 {
        return Err(format!("powershell.exe: código {}", output.status.code().unwrap_or(-1)));
    }
    Ok(Response { status, body: stdout[cut + 1..].to_vec() })
}
