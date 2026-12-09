//! Fuentes del ranking: 2700chess (principal, live) y FIDE (respaldo, mensual).

use std::collections::HashMap;

use serde_json::Value;

use crate::http;
use crate::model::{Category, Player, Snapshot};

const TOP: usize = 10;

/// Orden: 2700chess por la vía simple (WinHTTP), luego con `curl.exe` (truco 1), con PowerShell
/// (truco 2) y con un WebView2 oculto (truco 3, el más pesado); si todo falla, la FIDE.
/// `build_id` se actualiza si 2700chess cambió de versión.
/// Devuelve también el cliente HTTP que funcionó, para descargar las fotos por la misma vía.
pub fn fetch(build_id: &mut Option<String>) -> Result<(Snapshot, Option<http::Getter>), String> {
    let mut errors = Vec::new();
    let transports: [(&str, http::Getter); 3] = [
        ("WinHTTP", http::get),
        ("curl.exe", http::get_curl),
        ("PowerShell", http::get_powershell),
    ];
    for (name, get) in transports {
        match chess2700::fetch_http(build_id, get) {
            Ok(snapshot) => return Ok((snapshot.via(name), Some(get))),
            Err(e) => errors.push(format!("{name}: {e}")),
        }
    }
    match chess2700::fetch_webview(build_id) {
        // El WebView2 no descarga fotos: si se llegó aquí, curl.exe y PowerShell tampoco podrían.
        Ok(snapshot) => return Ok((snapshot.via("WebView2"), None)),
        Err(e) => errors.push(format!("WebView2: {e}")),
    }
    match fide::fetch() {
        Ok(snapshot) => Ok((snapshot, None)),
        Err(e) => {
            errors.push(format!("FIDE: {e}"));
            Err(errors.join(" · "))
        }
    }
}

/// Top 100 de Standard de 2700chess (ID FIDE y ruta de la foto) en una sola petición de ~36 KB.
/// Es la API interna que usa la web al elegir «100» jugadores por página.
pub fn top100_avatars(get: http::Getter) -> Result<Vec<(u32, String)>, String> {
    let url = "https://2700chess.com/next/main-table-men?sort=standard&per-page=100&page=1&format=standard";
    let response = get(url)?;
    if response.status != 200 {
        return Err(format!("HTTP {}", response.status));
    }
    let value: Value = serde_json::from_slice(&response.body).map_err(|e| e.to_string())?;
    let items = value["items"].as_array().ok_or("respuesta sin items")?;
    Ok(items
        .iter()
        .filter_map(|p| Some((p["fideid"].as_u64()? as u32, p["avatar"].as_str()?.to_string())))
        .collect())
}

fn between<'a>(text: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let from = text.find(start)? + start.len();
    let to = text[from..].find(end)? + from;
    Some(&text[from..to])
}

mod chess2700 {
    use super::*;

    const BASE: &str = "https://2700chess.com";
    /// (ruta JSON, página HTML, campo con el puesto en esa modalidad)
    const PAGES: [(&str, &str, &str); 3] = [
        ("index", "/", "live_standard_pos"),
        ("rapid", "/rapid", "live_rapid_pos"),
        ("blitz", "/blitz", "live_blitz_pos"),
    ];

    pub fn fetch_http(build_id: &mut Option<String>, get: http::Getter) -> Result<Snapshot, String> {
        let mut props = Vec::new();
        for (json, page, _) in PAGES {
            props.push(page_props(build_id, get, json, page)?);
        }
        snapshot(&props)
    }

    pub fn fetch_webview(build_id: &mut Option<String>) -> Result<Snapshot, String> {
        let pages = crate::webview::fetch(build_id.as_deref())?;
        *build_id = Some(pages.build_id);
        snapshot(&pages.props)
    }

    fn snapshot(props: &[Value]) -> Result<Snapshot, String> {
        let mut snapshot = Snapshot { source: "2700chess".into(), ..Default::default() };
        let mut newest = (0u64, String::new());
        for (i, (_, _, pos_field)) in PAGES.iter().enumerate() {
            snapshot.lists[i] = parse_players(&props[i], pos_field, &mut newest)?;
        }
        // Mismo texto que la cabecera de 2700chess: «Update: 19 October 2026, 12:24 GMT».
        snapshot.updated = if newest.1.is_empty() {
            "2700chess.com".into()
        } else {
            format!("Update: {} GMT", newest.1)
        };
        Ok(snapshot)
    }

    /// Pide el JSON de Next.js; si el `buildId` caducó (404) o no hay, lo saca del HTML.
    fn page_props(build_id: &mut Option<String>, get: http::Getter, json: &str, page: &str) -> Result<Value, String> {
        if let Some(id) = build_id.as_deref() {
            let response = get(&format!("{BASE}/_next/data/{id}/{json}.json"))?;
            match response.status {
                200 => {
                    if let Ok(mut value) = serde_json::from_slice::<Value>(&response.body) {
                        return Ok(value["pageProps"].take());
                    }
                }
                404 => {}
                status => return Err(format!("HTTP {status}")),
            }
        }

        let response = get(&format!("{BASE}{page}"))?;
        if response.status != 200 {
            return Err(format!("HTTP {}", response.status));
        }
        let html = String::from_utf8_lossy(&response.body);
        let raw = between(&html, "<script id=\"__NEXT_DATA__\" type=\"application/json\">", "</script>")
            .ok_or("no se encontró __NEXT_DATA__")?;
        let mut value: Value = serde_json::from_str(raw).map_err(|e| e.to_string())?;
        if let Some(id) = value["buildId"].as_str() {
            *build_id = Some(id.to_string());
        }
        Ok(value["props"]["pageProps"].take())
    }

    fn rating(value: &Value) -> Option<f32> {
        let rating = match value {
            Value::String(s) => s.parse().ok(),
            Value::Number(n) => n.as_f64().map(|n| n as f32),
            _ => None,
        };
        rating.filter(|r| *r > 0.0)
    }

    fn parse_players(props: &Value, pos_field: &str, newest: &mut (u64, String)) -> Result<Vec<Player>, String> {
        let data = props["data"].as_array().ok_or("respuesta sin lista de jugadores")?;
        let mut ranked: Vec<(u64, Player)> = data
            .iter()
            .filter_map(|p| {
                let pos = p[pos_field].as_u64()?;
                if let Some(text) = p["last_updated_gmt"].as_str() {
                    let key = date_key(text);
                    if key > newest.0 {
                        *newest = (key, text.to_string());
                    }
                }
                Some((
                    pos,
                    Player {
                        fide_id: p["fideid"].as_u64().unwrap_or(0) as u32,
                        name: p["name"].as_str().unwrap_or("?").to_string(),
                        flag: p["flag"].as_str().unwrap_or("").to_lowercase(),
                        ratings: [
                            rating(&p["standard_raiting"]),
                            rating(&p["rapid_raiting"]),
                            rating(&p["blitz_raiting"]),
                        ],
                        avatar: p["avatar"].as_str().filter(|a| a.starts_with("/file/avatar")).map(String::from),
                    },
                ))
            })
            .collect();
        if ranked.is_empty() {
            return Err("lista vacía".into());
        }
        ranked.sort_by_key(|(pos, _)| *pos);
        Ok(ranked.into_iter().take(TOP).map(|(_, p)| p).collect())
    }

    /// «19 October 2026, 12:24» → número ordenable.
    fn date_key(text: &str) -> u64 {
        const MONTHS: [&str; 12] = [
            "January", "February", "March", "April", "May", "June", "July", "August", "September", "October",
            "November", "December",
        ];
        let parts: Vec<&str> = text.split([' ', ',', ':']).filter(|s| !s.is_empty()).collect();
        let [day, month, year, hour, minute] = parts[..] else { return 0 };
        let month = MONTHS.iter().position(|m| *m == month).map_or(0, |m| m + 1) as u64;
        let n = |s: &str| s.parse::<u64>().unwrap_or(0);
        (((n(year) * 100 + month) * 100 + n(day)) * 100 + n(hour)) * 100 + n(minute)
    }
}

mod fide {
    use super::*;

    const LISTS: [&str; 3] = ["open", "men_rapid", "men_blitz"];

    struct Row {
        id: u32,
        name: String,
        flag: String,
        rating: Option<f32>,
    }

    pub fn fetch() -> Result<Snapshot, String> {
        let mut month = String::new();
        let mut tables: Vec<Vec<Row>> = Vec::new();
        for list in LISTS {
            let response = http::get(&format!("https://ratings.fide.com/a_top.php?list={list}"))?;
            if response.status != 200 {
                return Err(format!("HTTP {}", response.status));
            }
            let html = String::from_utf8_lossy(&response.body);
            if month.is_empty() {
                month = between(&html, "Top 100 Players ", "<").unwrap_or("").trim().to_string();
            }
            let rows = parse_rows(&html);
            if rows.is_empty() {
                return Err(format!("lista {list} vacía"));
            }
            tables.push(rows);
        }

        // Cada lista solo trae su rating: se cruzan por ID FIDE.
        let mut players: HashMap<u32, Player> = HashMap::new();
        for (i, rows) in tables.iter().enumerate() {
            for row in rows {
                let player = players.entry(row.id).or_insert_with(|| Player {
                    fide_id: row.id,
                    name: row.name.clone(),
                    flag: row.flag.clone(),
                    ratings: [None; 3],
                    avatar: None,
                });
                player.ratings[i] = row.rating;
            }
        }

        let mut snapshot = Snapshot {
            source: "FIDE".into(),
            updated: format!("FIDE · {month}"),
            ..Default::default()
        };
        for category in Category::ALL {
            let i = category.index();
            snapshot.lists[i] = tables[i].iter().take(TOP).filter_map(|r| players.get(&r.id).cloned()).collect();
        }
        Ok(snapshot)
    }

    fn parse_rows(html: &str) -> Vec<Row> {
        html.split("<a href=/profile/")
            .skip(1)
            .filter_map(|chunk| {
                let (id, rest) = chunk.split_once('>')?;
                let name = rest.split('<').next()?.trim();
                Some(Row {
                    id: id.trim().parse().ok()?,
                    name: name.to_string(),
                    flag: between(rest, "/images/flags/", ".svg").unwrap_or("").to_lowercase(),
                    rating: between(rest, "rating_column>", "<").and_then(|r| r.trim().parse().ok()),
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use crate::http;

    fn check(snapshot: &crate::model::Snapshot) {
        println!("{} · {}", snapshot.source, snapshot.updated);
        for list in &snapshot.lists {
            assert_eq!(list.len(), super::TOP);
        }
    }

    #[test]
    #[ignore = "hace peticiones reales"]
    fn chess2700_curl() {
        check(&super::chess2700::fetch_http(&mut None, http::get_curl).unwrap());
    }

    #[test]
    #[ignore = "hace peticiones reales"]
    fn chess2700_powershell() {
        check(&super::chess2700::fetch_http(&mut None, http::get_powershell).unwrap());
    }

    #[test]
    #[ignore = "hace peticiones reales"]
    fn chess2700_webview() {
        check(&super::chess2700::fetch_webview(&mut None).unwrap());
    }

    #[test]
    #[ignore = "hace peticiones reales"]
    fn full_chain() {
        let mut build_id = None;
        check(&super::fetch(&mut build_id).unwrap().0);
    }

    #[test]
    #[ignore = "hace peticiones reales"]
    fn fide_live() {
        check(&super::fide::fetch().unwrap());
    }
}
