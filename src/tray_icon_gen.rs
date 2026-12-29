use crate::config::QuotaDisplayMode;
use std::f32::consts::PI;

/// Renderiza um ícone RGBA 32x32 dinâmico para a bandeja do Windows:
/// - Um anel de progresso proporcional ao percentual restante (modo `Remaining`)
///   ou ao percentual em uso (modo `Used`), preservando a cor de saúde pelo restante:
///   verde (>= 60% restante), amarelo/âmbar (25..59%), vermelho (< 25%), cinza se erro/carregando.
pub fn render_tray_rgba(remaining_percent: Option<u8>, mode: QuotaDisplayMode) -> (Vec<u8>, u32, u32) {
    let size: u32 = 32;
    let s = size as f32;
    let cx = s / 2.0;
    let cy = s / 2.0;
    let outer_r = s * 0.46;
    let inner_r = s * 0.25;
    let mut rgba = vec![0u8; (size * size * 4) as usize];

    let (fg_r, fg_g, fg_b, fill_frac) = match remaining_percent {
        None => (148u8, 163u8, 184u8, 1.0f32), // cinza (carregando/erro)
        Some(rem) => {
            let fill = mode.display_percent(rem) as f32 / 100.0;
            if rem >= 60 {
                (0u8, 230u8, 150u8, fill) // esmeralda
            } else if rem >= 25 {
                (255u8, 183u8, 3u8, fill) // âmbar
            } else {
                (255u8, 77u8, 109u8, fill) // vermelho coral
            }
        }
    };

    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let dist = dx.hypot(dy);
            let idx = ((y * size + x) * 4) as usize;

            if dist <= outer_r + 0.6 {
                let edge_alpha = if dist <= outer_r - 0.5 {
                    255u8
                } else {
                    ((outer_r + 0.6 - dist) * 230.0).clamp(0.0, 255.0) as u8
                };

                if dist >= inner_r {
                    // Ângulo começando no topo (12h) no sentido horário (0.0 .. 1.0)
                    let mut angle = dy.atan2(dx) + PI / 2.0;
                    if angle < 0.0 {
                        angle += 2.0 * PI;
                    }
                    let norm = angle / (2.0 * PI);
                    if fill_frac > 0.0 && norm <= fill_frac {
                        rgba[idx] = fg_r;
                        rgba[idx + 1] = fg_g;
                        rgba[idx + 2] = fg_b;
                        rgba[idx + 3] = edge_alpha;
                    } else {
                        // Trilha escura do anel
                        rgba[idx] = 48;
                        rgba[idx + 1] = 52;
                        rgba[idx + 2] = 74;
                        rgba[idx + 3] = edge_alpha;
                    }
                } else {
                    // Miolo escuro + pontinho colorido central indicando status
                    if dist <= s * 0.11 {
                        rgba[idx] = fg_r;
                        rgba[idx + 1] = fg_g;
                        rgba[idx + 2] = fg_b;
                        rgba[idx + 3] = 255;
                    } else {
                        rgba[idx] = 16;
                        rgba[idx + 1] = 18;
                        rgba[idx + 2] = 32;
                        rgba[idx + 3] = 255;
                    }
                }
            }
        }
    }

    (rgba, size, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count_ring_color(rgba: &[u8], size: u32, rgb: (u8, u8, u8)) -> usize {
        let s = size as f32;
        let cx = s / 2.0;
        let cy = s / 2.0;
        let outer_r = s * 0.46;
        let inner_r = s * 0.25;
        let mut count = 0;
        for y in 0..size {
            for x in 0..size {
                let dist = (x as f32 + 0.5 - cx).hypot(y as f32 + 0.5 - cy);
                if dist >= inner_r && dist <= outer_r + 0.6 {
                    let idx = ((y * size + x) * 4) as usize;
                    if (rgba[idx], rgba[idx + 1], rgba[idx + 2]) == rgb {
                        count += 1;
                    }
                }
            }
        }
        count
    }

    #[test]
    fn used_mode_inverts_ring_fill_while_preserving_health_color() {
        let green = (0u8, 230u8, 150u8);
        let red = (255u8, 77u8, 109u8);

        let (rem_rgba, w, _) = render_tray_rgba(Some(80), QuotaDisplayMode::Remaining);
        let (used_rgba, _, _) = render_tray_rgba(Some(80), QuotaDisplayMode::Used);
        let rem_green = count_ring_color(&rem_rgba, w, green);
        let used_green = count_ring_color(&used_rgba, w, green);
        assert!(rem_green > used_green * 3);
        assert!(used_green > 0);

        let (zero_used, _, _) = render_tray_rgba(Some(100), QuotaDisplayMode::Used);
        assert_eq!(count_ring_color(&zero_used, w, green), 0);

        let (full_used, _, _) = render_tray_rgba(Some(0), QuotaDisplayMode::Used);
        let (full_rem, _, _) = render_tray_rgba(Some(100), QuotaDisplayMode::Remaining);
        assert_eq!(
            count_ring_color(&full_used, w, red),
            count_ring_color(&full_rem, w, green)
        );
    }
}
