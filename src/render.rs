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

pub enum Hit {
    Refresh,
    Close,
    Column(Category),
    Body,
}

pub fn hit_test(x: f32, y: f32) -> Hit {
    if y < TITLE_H && x >= REFRESH.0 && x < REFRESH.1 {
        return Hit::Refresh;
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
            Ok(Self { d2d, wic, formats, target: None, flags: HashMap::new(), photos: HashMap::new(), dpi })
        }
    }

    pub fn set_dpi(&mut self, dpi: f32) {
        self.dpi = dpi;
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
        unsafe {
            (|| -> Result<ID2D1Bitmap> {
                let stream = self.wic.CreateStream()?;
                stream.InitializeFromMemory(&bytes)?;
                let decoder = self.wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnLoad)?;
                let frame = decoder.GetFrame(0)?;
                let source: IWICBitmapSource = match size {
                    Some(px) => {
                        let scaler = self.wic.CreateBitmapScaler()?;
                        scaler.Initialize(&frame, px, px, WICBitmapInterpolationModeHighQualityCubic)?;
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

    pub fn draw(&mut self, hwnd: HWND, view: &View) {
        let Ok((target, brush)) = self.ensure_target(hwnd) else { return };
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
        text(&f.icon, "\u{E72C}", rect(REFRESH.0, 0.0, REFRESH.1, TITLE_H), if view.busy { MUTED } else { TITLE_FG });
        text(&f.icon, "\u{E711}", rect(CLOSE.0, 0.0, CLOSE.1, TITLE_H), TITLE_FG);
        text(&f.small, &view.subtitle, rect(8.0, TITLE_H - 3.0, WIDTH - 8.0, TABLE_Y - 2.0), if view.alert {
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

        if let Err(e) = unsafe { target.EndDraw(None, None) } {
            if e.code() == D2DERR_RECREATE_TARGET {
                self.target = None;
                self.flags.clear();
                self.photos.clear();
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
