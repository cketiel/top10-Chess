//! Truco 3: un WebView2 oculto (el motor de Edge que trae Windows 11). Es un navegador real, así que
//! Cloudflare lo deja pasar, pero arranca procesos de Edge (~100 MB durante unos segundos): solo se usa
//! si fallan la vía simple, `curl.exe` y PowerShell. Se ejecuta en el hilo de descarga, con su propio bucle de mensajes.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::Value;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    NavigationCompletedEventHandler, WebMessageReceivedEventHandler, take_pwstr,
};
use windows::Win32::Foundation::{E_FAIL, HWND};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, PCWSTR, PWSTR, w};

use crate::store;

const TIMEOUT: Duration = Duration::from_secs(45);
/// Página ligera del mismo dominio: basta para que los `fetch` del script vayan como desde la web.
const START_URL: &str = "https://2700chess.com/robots.txt";

pub struct Pages {
    pub build_id: String,
    /// `pageProps` de index, rapid y blitz, en ese orden.
    pub props: Vec<Value>,
}

fn script(build_id: Option<&str>) -> String {
    let id = build_id.map_or("null".to_string(), |id| format!("{id:?}"));
    format!(
        r#"(async () => {{
  try {{
    let id = {id};
    const get = async (page) => {{
      const r = await fetch(`/_next/data/${{id}}/${{page}}.json`);
      if (!r.ok) throw new Error('HTTP ' + r.status);
      return (await r.json()).pageProps;
    }};
    const refreshId = async () => {{
      const html = await (await fetch('/')).text();
      id = /"buildId":"([^"]+)"/.exec(html)[1];
    }};
    if (!id) await refreshId();
    const props = [];
    for (const page of ['index', 'rapid', 'blitz']) {{
      try {{ props.push(await get(page)); }}
      catch (e) {{ if (props.length) throw e; await refreshId(); props.push(await get(page)); }}
    }}
    chrome.webview.postMessage(JSON.stringify({{ buildId: id, props }}));
  }} catch (e) {{
    chrome.webview.postMessage(JSON.stringify({{ error: String(e) }}));
  }}
}})();"#
    )
}

pub fn fetch(build_id: Option<&str>) -> Result<Pages, String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let hwnd = CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            w!(""),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )
        .map_err(|e| e.to_string())?;
        let result = run(hwnd, build_id);
        let _ = DestroyWindow(hwnd);
        result
    }
}

fn run(hwnd: HWND, build_id: Option<&str>) -> Result<Pages, String> {
    let err = |e: webview2_com::Error| format!("{e:?}");
    unsafe {
        let folder = HSTRING::from(store::webview_dir().as_os_str());
        let (tx, rx) = mpsc::channel();
        CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
            Box::new(move |handler| {
                CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &folder, None, &handler)
                    .map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(move |result, environment| {
                result?;
                tx.send(environment).map_err(|_| windows::core::Error::from(E_FAIL))
            }),
        )
        .map_err(err)?;
        let environment = rx.recv().ok().flatten().ok_or("WebView2 no disponible")?;

        let (tx, rx) = mpsc::channel();
        CreateCoreWebView2ControllerCompletedHandler::wait_for_async_operation(
            Box::new(move |handler| {
                environment.CreateCoreWebView2Controller(hwnd, &handler).map_err(webview2_com::Error::WindowsError)
            }),
            Box::new(move |result, controller| {
                result?;
                tx.send(controller).map_err(|_| windows::core::Error::from(E_FAIL))
            }),
        )
        .map_err(err)?;
        let controller = rx.recv().ok().flatten().ok_or("sin controlador de WebView2")?;
        let result = navigate_and_wait(&controller, build_id);
        let _ = controller.Close();
        result
    }
}

unsafe fn navigate_and_wait(controller: &ICoreWebView2Controller, build_id: Option<&str>) -> Result<Pages, String> {
    unsafe {
        let webview = controller.CoreWebView2().map_err(|e| e.to_string())?;
        let (tx, rx) = mpsc::channel::<String>();

        let mut token = Default::default();
        let tx_message = tx.clone();
        webview
            .add_WebMessageReceived(
                &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let mut message = PWSTR::null();
                        args.TryGetWebMessageAsString(&mut message)?;
                        let _ = tx_message.send(take_pwstr(message));
                    }
                    Ok(())
                })),
                &mut token,
            )
            .map_err(|e| e.to_string())?;

        let script = HSTRING::from(script(build_id));
        let page = webview.clone();
        webview
            .add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                    let mut ok = BOOL::default();
                    if let Some(args) = args {
                        args.IsSuccess(&mut ok)?;
                    }
                    if ok.as_bool() {
                        page.ExecuteScript(&script, None)?;
                    } else {
                        let _ = tx.send(r#"{"error":"no se pudo cargar 2700chess"}"#.to_string());
                    }
                    Ok(())
                })),
                &mut token,
            )
            .map_err(|e| e.to_string())?;

        webview.Navigate(&HSTRING::from(START_URL)).map_err(|e| e.to_string())?;
        let message = pump_until(&rx, TIMEOUT)?;

        let mut value: Value = serde_json::from_str(&message).map_err(|e| e.to_string())?;
        if let Some(error) = value["error"].as_str() {
            return Err(error.to_string());
        }
        let build_id = value["buildId"].as_str().ok_or("respuesta sin buildId")?.to_string();
        let props = match value["props"].take() {
            Value::Array(props) if props.len() == 3 => props,
            _ => return Err("respuesta incompleta".into()),
        };
        Ok(Pages { build_id, props })
    }
}

/// Bombea mensajes del hilo hasta recibir el resultado o agotar el tiempo.
fn pump_until(rx: &mpsc::Receiver<String>, timeout: Duration) -> Result<String, String> {
    let deadline = Instant::now() + timeout;
    unsafe {
        // Temporizador del hilo: despierta GetMessage aunque no llegue nada más.
        let timer = SetTimer(None, 0, 250, None);
        let mut msg = MSG::default();
        let result = loop {
            if let Ok(message) = rx.try_recv() {
                break Ok(message);
            }
            if Instant::now() >= deadline {
                break Err("tiempo agotado".to_string());
            }
            if !GetMessageW(&mut msg, None, 0, 0).as_bool() {
                break Err("bucle de mensajes cerrado".to_string());
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        };
        let _ = KillTimer(None, timer);
        result
    }
}
