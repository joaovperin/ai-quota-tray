use std::f32::consts::PI;

/// Renderiza um ícone RGBA 32x32 dinâmico para a bandeja do Windows:
/// - Um anel de progresso proporcional ao percentual restante (0..100%)
/// - Cor dinâmica: verde (>= 60%), amarelo/âmbar (25..59%), vermelho (< 25%), cinza se erro/carregando
pub fn render_tray_rgba(percent: Option<u8>) -> (Vec<u8>, u32, u32) {
    let size: u32 = 32;
    let s = size as f32;
    let cx = s / 2.0;
    let cy = s / 2.0;
    let outer_r = s * 0.46;
    let inner_r = s * 0.25;
    let mut rgba = vec![0u8; (size * size * 4) as usize];

    let (fg_r, fg_g, fg_b, fill_frac) = match percent {
        None => (148u8, 163u8, 184u8, 1.0f32), // cinza (carregando/erro)
        Some(p) if p >= 60 => (0u8, 230u8, 150u8, p as f32 / 100.0), // esmeralda
        Some(p) if p >= 25 => (255u8, 183u8, 3u8, p as f32 / 100.0), // âmbar
        Some(p) => (255u8, 77u8, 109u8, p as f32 / 100.0),           // vermelho coral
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
                    if norm <= fill_frac {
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
