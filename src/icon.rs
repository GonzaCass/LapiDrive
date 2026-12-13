use crate::daemon::DaemonStatus;
use crate::error::{LapiError, Result};
use tray_icon::Icon;

/// Icono Retro-Bit 16-bit de 24x24 píxeles:
/// Marco de cartucho/drive oscuro con borde neón brillante, etiqueta pixelada
/// y flechas bidireccionales de sincronización ↑↓ de máximo contraste.
/// `.` = transparente
/// `K` = contorno exterior oscuro
/// `B` = cuerpo interior oscuro (fondo del icono)
/// `R` = borde luminoso (rim) según estado
/// `M` = acento medio (bloque drive/barra)
/// `W` = blanco puro (flechas ↑↓ de sincronización)
/// `G` = brillo / LED indicador
pub const RETRO_ICON_24X24: [&str; 24] = [
    "....KKKKKKKKKKKKKKKK....",
    "..KKRRRRRRRRRRRRRRRRKK..",
    ".KRRBBBBBBBBBBBBBBBBRRK.",
    ".KRBBBBBBBBBBBBBBBBBBKK.",
    "KRBBMMMMMMMMMMMMMMMMBBRK",
    "KRBBMGGGGGGGGGGGGGGMBBRK",
    "KRBBMMMMMMMMMMMMMMMMBBRK",
    "KRBBBBBBBBBBBBBBBBBBBBRK",
    "KRBBBBBBWWBBBBBBBBBBBBRK",
    "KRBBBBBWWWWBBBBBBBBBBBRK",
    "KRBBBBWWWWWWBBBBWWBBBBRK",
    "KRBBBBBBWWBBBBBBWWBBBBRK",
    "KRBBBBBBWWBBBBBBWWBBBBRK",
    "KRBBBBBBWWBBBBWWWWWWBBRK",
    "KRBBBBBBBBBBBBBWWWWBBBRK",
    "KRBBBBBBBBBBBBBBWWBBBBRK",
    "KRBBBBBBBBBBBBBBBBBBBBRK",
    "KRBBMMMMMMMMMMMMMMMMBBRK",
    "KRBBMBBBBBBBBBBBBGGMBBRK",
    "KRBBMBBBBBBBBBBBBGGMBBRK",
    ".KRBMMMMMMMMMMMMMMMMBRK.",
    ".KRRBBBBBBBBBBBBBBBBRRK.",
    "..KKRRRRRRRRRRRRRRRRKK..",
    "....KKKKKKKKKKKKKKKK....",
];

#[derive(Debug, Clone, Copy)]
pub struct RetroPalette {
    pub outline: [u8; 4],
    pub body: [u8; 4],
    pub rim: [u8; 4],
    pub mid: [u8; 4],
    pub white: [u8; 4],
    pub glow: [u8; 4],
}

impl RetroPalette {
    pub fn for_status(status: &DaemonStatus) -> Self {
        match status {
            DaemonStatus::Idle => Self {
                outline: [9, 13, 24, 255],      // #090D18
                body: [17, 24, 43, 255],        // #11182B
                rim: [56, 189, 248, 255],       // #38BDF8 cian retro brillante
                mid: [30, 64, 175, 255],        // #1E40AF azul consola
                white: [248, 250, 252, 255],    // #F8FAFC blanco puro
                glow: [125, 211, 252, 255],     // #7DD3FC LED cian
            },
            DaemonStatus::Syncing => Self {
                outline: [6, 20, 15, 255],      // #06140F
                body: [12, 34, 26, 255],        // #0C221A
                rim: [52, 211, 153, 255],       // #34D399 verde neón
                mid: [5, 150, 105, 255],        // #059669 esmeralda
                white: [240, 253, 244, 255],    // #F0FDF4
                glow: [167, 243, 208, 255],     // #A7F3D0 LED verde
            },
            DaemonStatus::Paused => Self {
                outline: [20, 18, 12, 255],     // #14120C
                body: [35, 31, 22, 255],        // #231F16
                rim: [251, 191, 36, 255],       // #FBBF24 ámbar retro
                mid: [180, 83, 9, 255],         // #B45309
                white: [254, 243, 199, 255],    // #FEF3C7
                glow: [253, 224, 71, 255],      // #FDE047
            },
            DaemonStatus::Error(_) => Self {
                outline: [28, 8, 10, 255],      // #1C080A
                body: [48, 14, 18, 255],        // #300E12
                rim: [248, 113, 113, 255],      // #F87171 rojo arcade
                mid: [185, 28, 28, 255],        // #B91C1C
                white: [255, 255, 255, 255],    // #FFFFFF
                glow: [254, 202, 202, 255],     // #FECACA
            },
        }
    }
}

/// Renderiza el sprite 24x24 con escalado nearest-neighbor (pixel-perfect) a `(24 * scale) x (24 * scale)`.
pub fn render_retro_rgba(palette: RetroPalette, scale: usize) -> (Vec<u8>, u32) {
    let dim = 24 * scale;
    let mut rgba = vec![0u8; dim * dim * 4];

    for (sy, row) in RETRO_ICON_24X24.iter().enumerate() {
        for (sx, ch) in row.chars().enumerate() {
            let color = match ch {
                'K' => palette.outline,
                'B' => palette.body,
                'R' => palette.rim,
                'M' => palette.mid,
                'W' => palette.white,
                'G' => palette.glow,
                _ => [0, 0, 0, 0],
            };
            if color[3] == 0 {
                continue;
            }
            for dy in 0..scale {
                for dx in 0..scale {
                    let px = sx * scale + dx;
                    let py = sy * scale + dy;
                    let idx = (py * dim + px) * 4;
                    rgba[idx..idx + 4].copy_from_slice(&color);
                }
            }
        }
    }

    (rgba, dim as u32)
}

/// Construye un `tray_icon::Icon` 48x48 estilo retro-bit para la bandeja del sistema de Windows.
pub fn build_tray_icon(status: &DaemonStatus) -> Result<Icon> {
    let palette = RetroPalette::for_status(status);
    let (rgba, dim) = render_retro_rgba(palette, 2);
    Icon::from_rgba(rgba, dim, dim)
        .map_err(|e| LapiError::Tray(format!("Error generando icono retro-bit: {e}")))
}

/// Genera un SVG pixel-perfect (`crispEdges`) del icono retro-bit 24x24 para la interfaz web y favicon.
pub fn retro_svg(status: &DaemonStatus) -> String {
    let p = RetroPalette::for_status(status);
    let hex = |c: [u8; 4]| format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2]);

    let mut rects = String::new();
    for (y, row) in RETRO_ICON_24X24.iter().enumerate() {
        for (x, ch) in row.chars().enumerate() {
            let fill = match ch {
                'K' => hex(p.outline),
                'B' => hex(p.body),
                'R' => hex(p.rim),
                'M' => hex(p.mid),
                'W' => hex(p.white),
                'G' => hex(p.glow),
                _ => continue,
            };
            rects.push_str(&format!(
                "<rect x=\"{x}\" y=\"{y}\" width=\"1\" height=\"1\" fill=\"{fill}\"/>"
            ));
        }
    }

    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 24 24\" shape-rendering=\"crispEdges\">{rects}</svg>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retro_sprite_is_24x24() {
        assert_eq!(RETRO_ICON_24X24.len(), 24);
        for row in RETRO_ICON_24X24 {
            assert_eq!(row.len(), 24);
        }
    }

    #[test]
    fn renders_48x48_rgba_and_svg() {
        let (rgba, dim) = render_retro_rgba(RetroPalette::for_status(&DaemonStatus::Idle), 2);
        assert_eq!(dim, 48);
        assert_eq!(rgba.len(), 48 * 48 * 4);
        let svg = retro_svg(&DaemonStatus::Syncing);
        assert!(svg.contains("viewBox=\"0 0 24 24\""));
    }
}
