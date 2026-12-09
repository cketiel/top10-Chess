//! Estado persistente (posición, modalidad, caché de datos) y caché de banderas en %LOCALAPPDATA%\ChessTop10.

use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::http;
use crate::model::{Category, Snapshot};

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub x: Option<i32>,
    pub y: Option<i32>,
    /// No se guarda: el widget siempre arranca en Standard.
    #[serde(skip)]
    pub category: Category,
    pub build_id: Option<String>,
    /// Momento (Unix) de la próxima descarga automática.
    pub next_fetch: u64,
    /// Ya se rellenó la caché con las fotos del Top 100 de Standard (se hace una sola vez).
    pub photos_seeded: bool,
    /// Momento (Unix) de la última consulta correcta, para mostrar «checked HH:MM GMT».
    pub last_check: u64,
    pub snapshot: Option<Snapshot>,
}

pub fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    base.join("ChessTop10")
}

/// Perfil del WebView2 oculto (cookies de Cloudflare incluidas).
pub fn webview_dir() -> PathBuf {
    dir().join("webview2")
}

fn state_path() -> PathBuf {
    dir().join("state.json")
}

pub fn load() -> State {
    fs::read(state_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save(state: &State) {
    let _ = fs::create_dir_all(dir());
    if let Ok(bytes) = serde_json::to_vec(state) {
        let tmp = state_path().with_extension("tmp");
        if fs::write(&tmp, bytes).is_ok() {
            let _ = fs::rename(tmp, state_path());
        }
    }
}

/// El código viene de internet: solo se aceptan letras y guiones para no salir de la carpeta.
fn valid_code(code: &str) -> bool {
    !code.is_empty() && code.len() <= 8 && code.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')
}

pub fn flag_path(code: &str) -> Option<PathBuf> {
    valid_code(code).then(|| dir().join("flags").join(format!("{code}.png")))
}

/// Bandera FIDE (código «ff» en 2700chess, jugadores sin federación nacional). No existe en flagcdn:
/// va dentro del ejecutable (24×16 px, 970 bytes, recortada del sprite de 2700chess).
const FIDE_FLAG: &[u8] = include_bytes!("../assets/flag-fide.png");

/// Descarga las banderas que falten (40×30 px, flagcdn.com). Se llama desde el hilo de descarga.
pub fn download_flags(snapshot: &Snapshot) {
    let _ = fs::create_dir_all(dir().join("flags"));
    for player in snapshot.lists.iter().flatten() {
        let Some(path) = flag_path(&player.flag) else { continue };
        if path.exists() {
            continue;
        }
        if player.flag == "ff" {
            let _ = fs::write(&path, FIDE_FLAG);
            continue;
        }
        if let Ok(response) = http::get(&format!("https://flagcdn.com/w40/{}.png", player.flag)) {
            if response.status == 200 && response.body.starts_with(b"\x89PNG") {
                let _ = fs::write(&path, &response.body);
            }
        }
    }
}

/// Caché de fotos por ID FIDE (`photos\1503014.webp`). Una foto que ya está no se vuelve a pedir
/// nunca, aunque 2700chess la cambie: basta con tener una. Sirve también con los datos de la FIDE.
pub fn photo_path(fide_id: u32) -> Option<PathBuf> {
    (fide_id != 0).then(|| dir().join("photos").join(format!("{fide_id}.webp")))
}

fn is_webp(bytes: &[u8]) -> bool {
    bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP"
}

/// Descarga solo las fotos que faltan en la caché (WebP 120×120, ~4 KB; 2700chess no ofrece otro
/// tamaño) con el cliente HTTP que funcionó para los datos. Devuelve cuántas descargó.
pub fn cache_photos<'a>(players: impl IntoIterator<Item = (u32, &'a str)>, get: http::Getter) -> usize {
    let _ = fs::create_dir_all(dir().join("photos"));
    let mut downloaded = 0;
    for (fide_id, avatar) in players {
        let Some(path) = photo_path(fide_id) else { continue };
        if path.exists() || !avatar.starts_with("/file/avatar") {
            continue;
        }
        let Ok(response) = get(&format!("https://2700chess.com{avatar}")) else { continue };
        if response.status == 200 && is_webp(&response.body) && response.body.len() <= 64 * 1024 {
            if fs::write(&path, &response.body).is_ok() {
                downloaded += 1;
            }
        }
    }
    downloaded
}

/// Jugadores con foto de una descarga (los Top 10 de las tres modalidades).
pub fn snapshot_avatars(snapshot: &Snapshot) -> Vec<(u32, &str)> {
    snapshot.lists.iter().flatten().filter_map(|p| Some((p.fide_id, p.avatar.as_deref()?))).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    #[ignore = "hace peticiones reales"]
    fn seed_top100_photos() {
        let (_, getter) = crate::sources::fetch(&mut None).unwrap();
        let get = getter.expect("2700chess no respondió por HTTP");
        let top = crate::sources::top100_avatars(get).unwrap();
        assert_eq!(top.len(), 100);
        let first = super::cache_photos(top.iter().map(|(id, a)| (*id, a.as_str())), get);
        let second = super::cache_photos(top.iter().map(|(id, a)| (*id, a.as_str())), get);
        let bytes: u64 = top
            .iter()
            .filter_map(|(id, _)| std::fs::metadata(super::photo_path(*id)?).ok())
            .map(|m| m.len())
            .sum();
        println!("primera pasada: {first} descargadas; segunda: {second}; caché: {bytes} bytes");
        assert_eq!(second, 0);
    }
}
