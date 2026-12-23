use crate::daemon::DaemonStatus;
use crate::error::{LapiError, Result};
use tray_icon::Icon;

/// Sprite 16-bit pixel-art 48x48 RGBA (disquete retro + nube con flechas de sincronización).
const ICON_48_RGBA: &[u8] = include_bytes!("../assets/icon-48.rgba");
const ICON_DIM: usize = 48;

/// SVG base con el ícono 16-bit 64x64 pixel-art embebido.
const ICON_BASE_SVG: &str = include_str!("../assets/icon-retrobit.svg");

#[derive(Debug, Clone, Copy)]
pub struct RetroPalette {
    pub led_core: [u8; 4],
    pub led_glow: [u8; 4],
    pub badge_border: [u8; 4],
    pub show_badge: bool,
}

impl RetroPalette {
    pub fn for_status(status: &DaemonStatus) -> Self {
        match status {
            DaemonStatus::Idle => Self {
                led_core: [74, 222, 128, 255],  // #4ADE80 verde LED reposo
                led_glow: [16, 185, 129, 255],  // #10B981
                badge_border: [9, 13, 24, 255],
                show_badge: false,
            },
            DaemonStatus::Syncing => Self {
                led_core: [56, 189, 248, 255],  // #38BDF8 cian activo
                led_glow: [2, 132, 199, 255],   // #0284C7
                badge_border: [9, 13, 24, 255],
                show_badge: true,
            },
            DaemonStatus::Paused | DaemonStatus::NeedsLogin(_) => Self {
                led_core: [251, 191, 36, 255],  // #FBBF24 ámbar pausado
                led_glow: [217, 119, 6, 255],   // #D97706
                badge_border: [20, 18, 12, 255],
                show_badge: true,
            },
            DaemonStatus::Error(_) => Self {
                led_core: [248, 113, 113, 255], // #F87171 rojo error
                led_glow: [220, 38, 38, 255],   // #DC2626
                badge_border: [28, 8, 10, 255],
                show_badge: true,
            },
        }
    }
}

/// Renderiza el ícono 16-bit en RGBA (48x48) con indicador LED de estado si corresponde.
pub fn render_retro_rgba(palette: RetroPalette, _scale: usize) -> (Vec<u8>, u32) {
    let mut rgba = ICON_48_RGBA.to_vec();

    if palette.show_badge {
        // Indicador pixel-art nítido en la esquina superior derecha (10x10 px)
        let bx0 = ICON_DIM - 12;
        let by0 = 2;
        for dy in 0..10 {
            for dx in 0..10 {
                // Esquinas recortadas para look 16-bit redondeado
                if (dx == 0 || dx == 9) && (dy == 0 || dy == 9) {
                    continue;
                }
                let color = if dx == 0 || dx == 9 || dy == 0 || dy == 9 {
                    palette.badge_border
                } else if dx == 1 || dx == 8 || dy == 1 || dy == 8 {
                    palette.led_glow
                } else {
                    palette.led_core
                };
                let px = bx0 + dx;
                let py = by0 + dy;
                let idx = (py * ICON_DIM + px) * 4;
                rgba[idx..idx + 4].copy_from_slice(&color);
            }
        }
    }

    (rgba, ICON_DIM as u32)
}

/// Construye un `tray_icon::Icon` 48x48 estilo retro-bit 16-bit para la bandeja del sistema de Windows.
pub fn build_tray_icon(status: &DaemonStatus) -> Result<Icon> {
    let palette = RetroPalette::for_status(status);
    let (rgba, dim) = render_retro_rgba(palette, 1);
    Icon::from_rgba(rgba, dim, dim)
        .map_err(|e| LapiError::Tray(format!("Error generando icono retro-bit: {e}")))
}

/// Devuelve el SVG con el ícono 16-bit pixel-art y, si está sincronizando/pausado/error, un LED de estado.
pub fn retro_svg(status: &DaemonStatus) -> String {
    let p = RetroPalette::for_status(status);
    if !p.show_badge {
        return ICON_BASE_SVG.to_string();
    }
    let hex = |c: [u8; 4]| format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2]);
    let overlay = format!(
        "<g shape-rendering=\"crispEdges\">\
         <rect x=\"48\" y=\"2\" width=\"12\" height=\"12\" rx=\"3\" fill=\"{}\"/>\
         <rect x=\"50\" y=\"4\" width=\"8\" height=\"8\" rx=\"2\" fill=\"{}\"/>\
         <rect x=\"52\" y=\"6\" width=\"4\" height=\"4\" fill=\"{}\"/>\
         </g></svg>",
        hex(p.badge_border),
        hex(p.led_glow),
        hex(p.led_core),
    );
    ICON_BASE_SVG.replacen("</svg>", &overlay, 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_rgba_is_48x48() {
        assert_eq!(ICON_48_RGBA.len(), ICON_DIM * ICON_DIM * 4);
    }

    #[test]
    fn renders_48x48_rgba_and_svg() {
        let (rgba, dim) = render_retro_rgba(RetroPalette::for_status(&DaemonStatus::Idle), 1);
        assert_eq!(dim, 48);
        assert_eq!(rgba.len(), 48 * 48 * 4);
        let svg = retro_svg(&DaemonStatus::Syncing);
        assert!(svg.contains("viewBox=\"0 0 64 64\""));
        assert!(svg.contains("data:image/png;base64,"));
    }
}
