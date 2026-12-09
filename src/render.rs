//! Dibujo con Direct2D + DirectWrite. Todas las medidas están en DIP (1/96 de pulgada):
//! Direct2D las escala según los DPI del monitor.

use std::collections::HashMap;

use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_UNKNOWN;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::{Interface, PCWSTR, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use crate::model::{Category, Player};

pub const WIDTH: f32 = 336.0;
const TITLE_H: f32 = 26.0;
const SUB_H: f32 = 18.0;
const HEAD_H: f32 = 22.0;
const ROW_H: f32 = 30.0;
/// Diámetro de la foto redonda.
const PHOTO: f32 = 24.0;
const ROWS: usize = 10;
pub const HEIGHT: f32 = TITLE_H + SUB_H + HEAD_H + ROW_H * ROWS as f32 + 1.0;
const TABLE_Y: f32 = TITLE_H + SUB_H;
/// Bordes de las columnas: #, Name (con foto), bandera, Rating, Rapid, Blitz.
const COLS: [f32; 7] = [0.0, 24.0, 166.0, 194.0, 248.0, 292.0, WIDTH];
/// Primera columna de ratings dentro de `COLS`.
const FIRST_RATING_COL: usize = 3;
const REFRESH: (f32, f32) = (WIDTH - 50.0, WIDTH - 27.0);
const CLOSE: (f32, f32) = (WIDTH - 26.0, WIDTH - 3.0);
/// Botón de GitHub: al final del subtítulo, bajo el de cerrar.
const GITHUB: (f32, f32) = CLOSE;
const SUB_Y: (f32, f32) = (TITLE_H - 3.0, TABLE_Y - 1.0);
pub const GITHUB_URL: &str = "https://github.com/cketiel/top10-Chess";
/// Ranking completo de la FIDE (Top lists), al que lleva el logo del título.
pub const FIDE_URL: &str = "https://ratings.fide.com/rankings.phtml";
const GITHUB_MARK: &[u8] = include_bytes!("../assets/github-mark-dark.png");
const FIDE_LOGO: &[u8] = include_bytes!("../assets/fide-logo.png");
/// Logo de la FIDE (156×110 px) en el título y su zona pulsable.
const FIDE_SIZE: (f32, f32) = (26.0, 18.3);
/// Lado del icono de GitHub, en DIP.
const GITHUB_PX: f32 = 13.0;
const FIDE_BOX: (f32, f32) = (36.0, 22.0);
const DEVELOPED_BY: &str = "Developed by Roger Rodríguez Navarro (cketiel)";
const FULL_RANKING: &str = "View full ranking";
/// Fondo de los botones con el ratón encima: oliva claro (cerrar, rojo de Windows).
const BUTTON_HOVER: u32 = 0xE1E7CC;
const CLOSE_HOVER: u32 = 0xE81123;

// Paleta inspirada en 2700chess.
const BG: u32 = 0xFFFFFF;
const TITLE_BG: u32 = 0xF3F4EC;
const TITLE_FG: u32 = 0x34441A;
const SUB_FG: u32 = 0x5B6450;
const ALERT_FG: u32 = 0xB3261E;
const HEAD_BG: u32 = 0x5A5A5A;
const HEAD_ACTIVE_BG: u32 = 0x6E8237;
const HEAD_FG: u32 = 0xFFFFFF;
const ROW_ALT: u32 = 0xF2F2F2;
const ACTIVE_TINT: u32 = 0xF7F9E8;
const GRID: u32 = 0xD6D6D6;
const BORDER: u32 = 0xB5B5B5;
const RANK_FG: u32 = 0x555555;
const NAME_FG: u32 = 0x1A1A1A;
const MUTED: u32 = 0x9A9A9A;
/// Colores de Rating, Rapid y Blitz, como en la imagen de referencia.
const RATING_FG: [u32; 3] = [0x111111, 0xB03A2E, 0x1F5FA8];
const PHOTO_RING: u32 = 0xC9C9C9;
const INITIALS_BG: u32 = 0x8A9A5B;

#[derive(Clone, Copy, PartialEq)]
pub enum Hit {
    Refresh,
    Close,
    Column(Category),
    /// Botón de GitHub: abre el repositorio.
    Github,
    /// Logo de la FIDE: abre su ranking completo.
    Fide,
    Body,
}

pub fn hit_test(x: f32, y: f32) -> Hit {
    if y < TITLE_H && x >= REFRESH.0 && x < REFRESH.1 {
        return Hit::Refresh;
    }
    if y >= SUB_Y.0 && y < SUB_Y.1 && x >= GITHUB.0 && x < GITHUB.1 {
        return Hit::Github;
    }
    if y < TITLE_H && x >= CLOSE.0 && x < CLOSE.1 {
        return Hit::Close;
    }
    if y >= TABLE_Y && y < TABLE_Y + HEAD_H {
        for category in Category::ALL {
            let (left, right) = column(category);
            if x >= left && x < right {
                return Hit::Column(category);
            }
        }
    }
    Hit::Body
}

fn column(category: Category) -> (f32, f32) {
    let i = FIRST_RATING_COL + category.index();
    (COLS[i], COLS[i + 1])
}

pub struct View<'a> {
    pub title: String,
    pub subtitle: String,
    pub alert: bool,
    pub busy: bool,
    pub category: Category,
    pub players: &'a [Player],
    /// Elemento pulsable bajo el ratón (botones, GitHub o FIDE): se resalta y muestra su tooltip.
    pub hover: Option<Hit>,
    /// Texto del tooltip de actualizar (cambia mientras descarga o en espera).
    pub refresh_tip: &'a str,
}

struct Formats {
    title: IDWriteTextFormat,
    icon: IDWriteTextFormat,
    small: IDWriteTextFormat,
    head: IDWriteTextFormat,
    left: IDWriteTextFormat,
    center: IDWriteTextFormat,
    right: IDWriteTextFormat,
    right_bold: IDWriteTextFormat,
    tiny: IDWriteTextFormat,
    initials: IDWriteTextFormat,
    head_icon: IDWriteTextFormat,
}

pub struct Renderer {
    d2d: ID2D1Factory,
    wic: IWICImagingFactory,
    formats: Formats,
    target: Option<(ID2D1HwndRenderTarget, ID2D1SolidColorBrush)>,
    /// Banderas ya decodificadas (None = archivo ilegible).
    flags: HashMap<String, Option<ID2D1Bitmap>>,
    /// Fotos ya decodificadas y reducidas al tamaño exacto en píxeles, por ruta del archivo.
    photos: HashMap<std::path::PathBuf, Option<ID2D1Bitmap>>,
    /// Iconos de GitHub y de la FIDE (dentro del ejecutable).
    marks: Option<(Option<ID2D1Bitmap>, Option<ID2D1Bitmap>)>,
    dw: IDWriteFactory,
    /// Centro horizontal del logo de la FIDE en el último dibujo (depende del ancho del título).
    fide_x: std::cell::Cell<f32>,
    dpi: f32,
}

fn rgb(c: u32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((c >> 16) & 0xFF) as f32 / 255.0,
        g: ((c >> 8) & 0xFF) as f32 / 255.0,
        b: (c & 0xFF) as f32 / 255.0,
        a: 1.0,
    }
}

fn rect(left: f32, top: f32, right: f32, bottom: f32) -> D2D_RECT_F {
    D2D_RECT_F { left, top, right, bottom }
}

fn text_format(
    dw: &IDWriteFactory,
    family: PCWSTR,
    size: f32,
    bold: bool,
    align: DWRITE_TEXT_ALIGNMENT,
) -> Result<IDWriteTextFormat> {
    unsafe {
        let weight = if bold { DWRITE_FONT_WEIGHT_SEMI_BOLD } else { DWRITE_FONT_WEIGHT_NORMAL };
        let format = dw.CreateTextFormat(
            family,
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("en-us"),
        )?;
        format.SetTextAlignment(align)?;
        format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        Ok(format)
    }
}

impl Renderer {
    pub fn new(dpi: f32) -> Result<Self> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dw: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let ui = w!("Segoe UI");
            let formats = Formats {
                title: text_format(&dw, ui, 14.0, true, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                icon: text_format(&dw, w!("Segoe MDL2 Assets"), 13.0, false, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                small: text_format(&dw, ui, 11.0, false, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                head: text_format(&dw, ui, 12.0, true, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                left: text_format(&dw, ui, 12.0, false, DWRITE_TEXT_ALIGNMENT_LEADING)?,
                center: text_format(&dw, ui, 12.0, false, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                right: text_format(&dw, ui, 12.0, false, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
                right_bold: text_format(&dw, ui, 12.0, true, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
                tiny: text_format(&dw, ui, 8.0, true, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                initials: text_format(&dw, ui, 9.5, true, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                head_icon: text_format(&dw, w!("Segoe MDL2 Assets"), 11.0, false, DWRITE_TEXT_ALIGNMENT_CENTER)?,
            };
            Ok(Self {
                d2d,
                wic,
                formats,
                target: None,
                flags: HashMap::new(),
                photos: HashMap::new(),
                marks: None,
                dw,
                fide_x: std::cell::Cell::new(-100.0),
                dpi,
            })
        }
    }

    pub fn set_dpi(&mut self, dpi: f32) {
        self.dpi = dpi;
        self.marks = None;
        self.photos.clear(); // Se reducen a píxeles exactos: con otros DPI hay que rehacerlas.
        if let Some((target, _)) = &self.target {
            unsafe { target.SetDpi(dpi, dpi) };
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if let Some((target, _)) = &self.target {
            unsafe {
                let _ = target.Resize(&D2D_SIZE_U { width, height });
            }
        }
    }

    /// Olvida las imágenes que no se pudieron cargar, para reintentarlo tras una descarga.
    pub fn forget_missing_images(&mut self) {
        self.flags.retain(|_, bitmap| bitmap.is_some());
        self.photos.retain(|_, bitmap| bitmap.is_some());
    }

    fn ensure_target(&mut self, hwnd: HWND) -> Result<(ID2D1HwndRenderTarget, ID2D1SolidColorBrush)> {
        if let Some(pair) = &self.target {
            return Ok(pair.clone());
        }
        unsafe {
            let mut rc = RECT::default();
            GetClientRect(hwnd, &mut rc)?;
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                // Por software: con la GPU el driver gráfico sumaba ~37 MB de RAM para una tabla estática.
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_UNKNOWN, alphaMode: D2D1_ALPHA_MODE_UNKNOWN },
                dpiX: self.dpi,
                dpiY: self.dpi,
                ..Default::default()
            };
            let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
                hwnd,
                pixelSize: D2D_SIZE_U { width: (rc.right - rc.left) as u32, height: (rc.bottom - rc.top) as u32 },
                presentOptions: D2D1_PRESENT_OPTIONS_NONE,
            };
            let target = self.d2d.CreateHwndRenderTarget(&props, &hwnd_props)?;
            let brush = target.CreateSolidColorBrush(&rgb(0), None)?;
            self.target = Some((target.clone(), brush.clone()));
            Ok((target, brush))
        }
    }

    /// Decodifica una imagen (PNG, WebP…) desde memoria, opcionalmente reducida a `size` píxeles.
    /// Desde memoria porque CreateDecoderFromFilename dejaba el archivo abierto y bloqueado.
    fn decode(&self, target: &ID2D1HwndRenderTarget, path: &std::path::Path, size: Option<u32>) -> Option<ID2D1Bitmap> {
        let bytes = std::fs::read(path).ok()?;
        self.decode_bytes(target, &bytes, size.map(|px| (px, px)))
    }

    fn decode_bytes(&self, target: &ID2D1HwndRenderTarget, bytes: &[u8], size: Option<(u32, u32)>) -> Option<ID2D1Bitmap> {
        unsafe {
            (|| -> Result<ID2D1Bitmap> {
                let stream = self.wic.CreateStream()?;
                stream.InitializeFromMemory(bytes)?;
                let decoder = self.wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)?;
                let frame = decoder.GetFrame(0)?;
                let source: IWICBitmapSource = match size {
                    Some((w, h)) => {
                        let scaler = self.wic.CreateBitmapScaler()?;
                        scaler.Initialize(&frame, w, h, WICBitmapInterpolationModeHighQualityCubic)?;
                        scaler.cast()?
                    }
                    None => frame.cast()?,
                };
                let converter = self.wic.CreateFormatConverter()?;
                converter.Initialize(
                    &source,
                    &GUID_WICPixelFormat32bppPBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeMedianCut,
                )?;
                target.CreateBitmapFromWicBitmap(&converter, None)
            })()
            .ok()
        }
    }

    fn flag(&mut self, target: &ID2D1HwndRenderTarget, code: &str) -> Option<ID2D1Bitmap> {
        if let Some(bitmap) = self.flags.get(code) {
            return bitmap.clone();
        }
        let path = crate::store::flag_path(code)?;
        if !path.exists() {
            return None; // Aún no descargada: se reintentará en el próximo dibujo.
        }
        let bitmap = self.decode(target, &path, None);
        self.flags.insert(code.to_string(), bitmap.clone());
        bitmap
    }

    /// La foto se reduce una sola vez al tamaño exacto en pantalla: ~2–5 KB de RAM por jugador.
    fn photo(&mut self, target: &ID2D1HwndRenderTarget, player: &Player) -> Option<ID2D1Bitmap> {
        let path = crate::store::photo_path(player.fide_id)?;
        if let Some(bitmap) = self.photos.get(&path) {
            return bitmap.clone();
        }
        if !path.exists() {
            return None;
        }
        let px = (PHOTO * self.dpi / 96.0).round() as u32;
        let bitmap = self.decode(target, &path, Some(px));
        self.photos.insert(path, bitmap.clone());
        bitmap
    }

    /// Ancho de un texto con un formato, en DIP.
    fn text_width(&self, format: &IDWriteTextFormat, s: &str) -> f32 {
        let wide: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            self.dw
                .CreateTextLayout(&wide, format, 1000.0, 40.0)
                .and_then(|layout| {
                    let mut m = DWRITE_TEXT_METRICS::default();
                    layout.GetMetrics(&mut m).map(|_| m.width)
                })
                .unwrap_or(120.0)
        }
    }

    /// ¿Está (x, y) sobre el logo de la FIDE del título?
    pub fn on_fide(&self, x: f32, y: f32) -> bool {
        let cx = self.fide_x.get();
        y >= (TITLE_H - FIDE_BOX.1) / 2.0 && y < (TITLE_H + FIDE_BOX.1) / 2.0 && (x - cx).abs() < FIDE_BOX.0 / 2.0
    }

    pub fn draw(&mut self, hwnd: HWND, view: &View) {
        let Ok((target, brush)) = self.ensure_target(hwnd) else { return };
        if self.marks.is_none() {
            // Reducidos de antemano a los píxeles exactos de pantalla con un filtro cúbico de alta calidad:
            // escalados al dibujar (lineal) quedaban pixelados.
            let px = |dip: f32| (dip * self.dpi / 96.0).round().max(1.0) as u32;
            self.marks = Some((
                self.decode_bytes(&target, GITHUB_MARK, Some((px(GITHUB_PX), px(GITHUB_PX)))),
                self.decode_bytes(&target, FIDE_LOGO, Some((px(FIDE_SIZE.0), px(FIDE_SIZE.1)))),
            ));
        }
        let (github, fide) = self.marks.clone().unwrap_or((None, None));
        // El título no llega al centro, así que el logo nunca lo pisa.
        let title_end = 8.0 + self.text_width(&self.formats.title, &view.title);
        // Fijo y alineado con la columna de banderas, para que se lea centrado; no se mueve
        // al cambiar entre Standard, Rapid y Blitz.
        let _ = title_end;
        self.fide_x.set((COLS[2] + COLS[3]) / 2.0);
        let fide_x = self.fide_x.get();
        let tip_widths: Vec<(String, f32)> = [view.refresh_tip, "Close", DEVELOPED_BY, FULL_RANKING]
            .iter()
            .map(|s| (s.to_string(), self.text_width(&self.formats.small, s) + 18.0))
            .collect();
        let tip_w = |s: &str| tip_widths.iter().find(|(t, _)| t == s).map_or(100.0, |(_, w)| *w);
        let flags: Vec<Option<ID2D1Bitmap>> =
            view.players.iter().take(ROWS).map(|p| self.flag(&target, &p.flag)).collect();
        let photos: Vec<Option<ID2D1Bitmap>> =
            view.players.iter().take(ROWS).map(|p| self.photo(&target, p)).collect();
        let f = &self.formats;
        let t = &target;
        let fill = |r: D2D_RECT_F, c: u32| unsafe {
            brush.SetColor(&rgb(c));
            t.FillRectangle(&r, &brush);
        };
        let text = |format: &IDWriteTextFormat, s: &str, r: D2D_RECT_F, c: u32| unsafe {
            brush.SetColor(&rgb(c));
            let wide: Vec<u16> = s.encode_utf16().collect();
            t.DrawText(&wide, format, &r, &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
        };
        let line = |x0: f32, y0: f32, x1: f32, y1: f32, c: u32| unsafe {
            brush.SetColor(&rgb(c));
            let _ = t.DrawLine(Vector2 { X: x0, Y: y0 }, Vector2 { X: x1, Y: y1 }, &brush, 1.0, None);
        };

        unsafe {
            target.BeginDraw();
            target.Clear(Some(&rgb(BG)));
        }

        // Título (en lugar de «Live Chess Ratings - 2700chess.com») y botón de actualizar.
        fill(rect(0.0, 0.0, WIDTH, TABLE_Y), TITLE_BG);
        text(&f.title, &view.title, rect(8.0, 0.0, REFRESH.0, TITLE_H), TITLE_FG);
        let rounded = |r: D2D_RECT_F, c: u32| unsafe {
            brush.SetColor(&rgb(c));
            t.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: 4.0, radiusY: 4.0 }, &brush);
        };
        let hot = |h: Hit| view.hover == Some(h);
        // Dibuja el icono a su tamaño real (ya reducido), centrado en el rectángulo y alineado
        // a píxeles enteros para que no se emborrone.
        let scale = self.dpi / 96.0;
        let picture = |b: &Option<ID2D1Bitmap>, r: D2D_RECT_F, opacity: f32| unsafe {
            if let Some(b) = b {
                let size = b.GetPixelSize();
                let (w, h) = (size.width as f32 / scale, size.height as f32 / scale);
                let snap = |v: f32| (v * scale).round() / scale;
                let left = snap((r.left + r.right - w) / 2.0);
                let top = snap((r.top + r.bottom - h) / 2.0);
                let dst = rect(left, top, left + w, top + h);
                t.DrawBitmap(b, Some(&dst), opacity, D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR, None);
            }
        };
        // Botones: actualizar con fondo oliva claro y cerrar con fondo rojo al pasar el ratón.
        if hot(Hit::Refresh) {
            rounded(rect(REFRESH.0 + 1.0, 3.0, REFRESH.1 - 1.0, TITLE_H - 3.0), BUTTON_HOVER);
        }
        if hot(Hit::Close) {
            rounded(rect(CLOSE.0 + 1.0, 3.0, CLOSE.1 - 1.0, TITLE_H - 3.0), CLOSE_HOVER);
        }
        let refresh_c = if hot(Hit::Refresh) { HEAD_ACTIVE_BG } else if view.busy { MUTED } else { TITLE_FG };
        text(&f.icon, "\u{E72C}", rect(REFRESH.0, 0.0, REFRESH.1, TITLE_H), refresh_c);
        text(&f.icon, "\u{E711}", rect(CLOSE.0, 0.0, CLOSE.1, TITLE_H), if hot(Hit::Close) { HEAD_FG } else { TITLE_FG });
        // Logo de la FIDE (enlace al ranking completo), centrado entre el título y los botones.
        let (bw, bh) = FIDE_BOX;
        let fide_box = rect(fide_x - bw / 2.0, (TITLE_H - bh) / 2.0, fide_x + bw / 2.0, (TITLE_H + bh) / 2.0);
        if hot(Hit::Fide) {
            rounded(fide_box, BUTTON_HOVER);
        }
        let (lw, lh) = FIDE_SIZE;
        let cy = TITLE_H / 2.0;
        picture(&fide, rect(fide_x - lw / 2.0, cy - lh / 2.0, fide_x + lw / 2.0, cy + lh / 2.0), if hot(Hit::Fide) { 1.0 } else { 0.85 });
        // GitHub, al final del subtítulo y bajo el botón de cerrar.
        let gh_box = rect(GITHUB.0 + 1.0, SUB_Y.0 + 0.5, GITHUB.1 - 1.0, SUB_Y.1 - 0.5);
        if hot(Hit::Github) {
            rounded(gh_box, BUTTON_HOVER);
        }
        let (gx, gy) = ((GITHUB.0 + GITHUB.1) / 2.0, (SUB_Y.0 + SUB_Y.1) / 2.0);
        picture(&github, rect(gx - 6.5, gy - 6.5, gx + 6.5, gy + 6.5), if hot(Hit::Github) { 1.0 } else { 0.7 });
        text(&f.small, &view.subtitle, rect(8.0, TITLE_H - 3.0, GITHUB.0 - 4.0, TABLE_Y - 2.0), if view.alert {
            ALERT_FG
        } else {
            SUB_FG
        });

        // Encabezado de la tabla; la columna activa se resalta.
        let active = view.category;
        let (active_left, active_right) = column(active);
        fill(rect(0.0, TABLE_Y, WIDTH, TABLE_Y + HEAD_H), HEAD_BG);
        fill(rect(active_left, TABLE_Y, active_right, TABLE_Y + HEAD_H), HEAD_ACTIVE_BG);
        for (i, label) in ["#", "Name", "", "Rating", "Rapid", "Blitz"].iter().enumerate() {
            text(&f.head, label, rect(COLS[i], TABLE_Y, COLS[i + 1], TABLE_Y + HEAD_H), HEAD_FG);
        }
        text(&f.head_icon, "\u{E7C1}", rect(COLS[2], TABLE_Y, COLS[3], TABLE_Y + HEAD_H), HEAD_FG);

        let body_y = TABLE_Y + HEAD_H;
        for row in 0..ROWS {
            let y = body_y + row as f32 * ROW_H;
            let bottom = y + ROW_H;
            fill(rect(0.0, y, WIDTH, bottom), if row % 2 == 1 { ROW_ALT } else { BG });
            fill(rect(active_left, y, active_right, bottom), ACTIVE_TINT);
            line(0.0, bottom - 0.5, WIDTH, bottom - 0.5, GRID);

            let Some(player) = view.players.get(row) else { continue };
            text(&f.center, &(row + 1).to_string(), rect(COLS[0], y, COLS[1], bottom), RANK_FG);
            // Foto redonda: un pincel con la imagen rellena el círculo.
            let cx = COLS[1] + 4.0 + PHOTO / 2.0;
            let cy = y + ROW_H / 2.0;
            let circle = D2D1_ELLIPSE { point: Vector2 { X: cx, Y: cy }, radiusX: PHOTO / 2.0, radiusY: PHOTO / 2.0 };
            match &photos[row] {
                Some(bitmap) => unsafe {
                    let size = bitmap.GetSize();
                    if let Ok(photo_brush) = target.CreateBitmapBrush(bitmap, None, None) {
                        let scale = PHOTO / size.width.max(1.0);
                        photo_brush.SetTransform(&Matrix3x2 {
                            M11: scale,
                            M12: 0.0,
                            M21: 0.0,
                            M22: scale,
                            M31: cx - PHOTO / 2.0,
                            M32: cy - PHOTO / 2.0,
                        });
                        target.FillEllipse(&circle, &photo_brush);
                    }
                },
                None => unsafe {
                    brush.SetColor(&rgb(INITIALS_BG));
                    target.FillEllipse(&circle, &brush);
                    let r = rect(cx - PHOTO / 2.0, cy - PHOTO / 2.0, cx + PHOTO / 2.0, cy + PHOTO / 2.0);
                    text(&f.initials, &initials(&player.name), r, HEAD_FG);
                },
            }
            unsafe {
                brush.SetColor(&rgb(PHOTO_RING));
                target.DrawEllipse(&circle, &brush, 1.0, None);
            }
            text(&f.left, &player.name, rect(COLS[1] + PHOTO + 10.0, y, COLS[2] - 3.0, bottom), NAME_FG);

            let flag_x = (COLS[2] + COLS[3]) / 2.0;
            let flag_rect = rect(flag_x - 9.0, cy - 6.0, flag_x + 9.0, cy + 6.0);
            match &flags[row] {
                Some(bitmap) => unsafe {
                    target.DrawBitmap(bitmap, Some(&flag_rect), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
                },
                None => text(&f.tiny, &player.flag.to_uppercase(), flag_rect, MUTED),
            }

            for category in Category::ALL {
                let (left, right) = column(category);
                let value = player.ratings[category.index()].map_or("—".to_string(), |r| format!("{r:.1}"));
                let format = if category == active { &f.right_bold } else { &f.right };
                text(format, &value, rect(left, y, right - 6.0, bottom), RATING_FG[category.index()]);
            }
        }

        for x in &COLS[1..COLS.len() - 1] {
            line(x + 0.5, TABLE_Y + HEAD_H, x + 0.5, HEIGHT, GRID);
        }
        unsafe {
            brush.SetColor(&rgb(BORDER));
            target.DrawRectangle(&rect(0.5, 0.5, WIDTH - 0.5, HEIGHT - 0.5), &brush, 1.0, None);
        }

        // Tooltip: caja blanca con borde gris y una sombra suave, como los menús de la web.
        // (texto, posición horizontal, arriba); los de la derecha se alinean por su borde derecho.
        let tip = match view.hover {
            Some(Hit::Refresh) => Some((view.refresh_tip, -(REFRESH.1 + 2.0), TITLE_H - 1.0)),
            Some(Hit::Close) => Some(("Close", -(CLOSE.1 - 1.0), TITLE_H - 1.0)),
            Some(Hit::Github) => Some((DEVELOPED_BY, -(GITHUB.1 - 1.0), SUB_Y.1 + 1.0)),
            Some(Hit::Fide) => Some((FULL_RANKING, fide_x - tip_w(FULL_RANKING) / 2.0, TITLE_H - 1.0)),
            _ => None,
        };
        if let Some((s, x, top)) = tip {
            let w = tip_w(s);
            let left = if x < 0.0 { -x - w } else { x }.clamp(4.0, WIDTH - 4.0 - w);
            let r = rect(left, top, left + w, top + 22.0);
            unsafe {
                brush.SetColor(&D2D1_COLOR_F { a: 0.12, ..rgb(0x000000) });
                let shadow = D2D1_ROUNDED_RECT { rect: rect(r.left + 1.0, r.top + 2.0, r.right + 1.0, r.bottom + 2.0), radiusX: 4.0, radiusY: 4.0 };
                target.FillRoundedRectangle(&shadow, &brush);
                let rr = D2D1_ROUNDED_RECT { rect: r, radiusX: 4.0, radiusY: 4.0 };
                brush.SetColor(&rgb(BG));
                target.FillRoundedRectangle(&rr, &brush);
                brush.SetColor(&rgb(BORDER));
                target.DrawRoundedRectangle(&rr, &brush, 1.0, None);
            }
            text(&f.small, s, rect(r.left + 9.0, r.top, r.right - 6.0, r.bottom), NAME_FG);
        }

        if let Err(e) = unsafe { target.EndDraw(None, None) } {
            if e.code() == D2DERR_RECREATE_TARGET {
                self.target = None;
                self.flags.clear();
                self.photos.clear();
                self.marks = None;
            }
        }
    }
}

/// «Carlsen, Magnus» → «MC»; «Erigaisi Arjun» → «EA».
fn initials(name: &str) -> String {
    let letter = |s: &str| s.trim().chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    match name.split_once(',') {
        Some((last, first)) => letter(first) + &letter(last),
        None => name.split_whitespace().take(2).map(letter).collect(),
    }
}
