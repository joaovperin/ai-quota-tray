use std::fs;
use std::path::PathBuf;

fn render_gauge_icon_rgba(size: u32) -> Vec<u8> {
    let s = size as f32;
    let cx = s / 2.0;
    let cy = s / 2.0;
    let outer_r = s * 0.45;
    let inner_r = s * 0.27;
    let mut rgba = vec![0u8; (size * size * 4) as usize];

    for y in 0..size {
        for x in 0..size {
            let dx = x as f32 + 0.5 - cx;
            let dy = y as f32 + 0.5 - cy;
            let dist = dx.hypot(dy);
            let i = ((y * size + x) * 4) as usize;

            if dist <= outer_r + 0.5 {
                let alpha = if dist <= outer_r - 0.5 {
                    255u8
                } else {
                    ((outer_r + 0.5 - dist) * 255.0).clamp(0.0, 255.0) as u8
                };

                if dist >= inner_r {
                    // Anel de quota em gradiente ciano -> esmeralda
                    let angle = dy.atan2(dx);
                    let norm = (angle + std::f32::consts::PI) / (2.0 * std::f32::consts::PI);
                    rgba[i] = (0.0 + norm * 30.0) as u8;
                    rgba[i + 1] = (210.0 + norm * 35.0).min(255.0) as u8;
                    rgba[i + 2] = (255.0 - norm * 90.0).max(140.0) as u8;
                    rgba[i + 3] = alpha;
                } else {
                    // Centro escuro com brilho sutil
                    rgba[i] = 16;
                    rgba[i + 1] = 18;
                    rgba[i + 2] = 30;
                    rgba[i + 3] = 255;
                }
            }
        }
    }
    rgba
}

fn build_ico_bytes(sizes: &[u32]) -> Vec<u8> {
    let mut images: Vec<(u32, Vec<u8>)> = Vec::new();
    for &sz in sizes {
        let rgba = render_gauge_icon_rgba(sz);
        let mut bmp = Vec::new();
        bmp.extend_from_slice(&40u32.to_le_bytes());
        bmp.extend_from_slice(&(sz as i32).to_le_bytes());
        bmp.extend_from_slice(&((sz * 2) as i32).to_le_bytes());
        bmp.extend_from_slice(&1u16.to_le_bytes());
        bmp.extend_from_slice(&32u16.to_le_bytes());
        bmp.extend_from_slice(&0u32.to_le_bytes());
        bmp.extend_from_slice(&((sz * sz * 4) as u32).to_le_bytes());
        bmp.extend_from_slice(&0i32.to_le_bytes());
        bmp.extend_from_slice(&0i32.to_le_bytes());
        bmp.extend_from_slice(&0u32.to_le_bytes());
        bmp.extend_from_slice(&0u32.to_le_bytes());

        for y in (0..sz).rev() {
            for x in 0..sz {
                let i = ((y * sz + x) * 4) as usize;
                bmp.push(rgba[i + 2]);
                bmp.push(rgba[i + 1]);
                bmp.push(rgba[i]);
                bmp.push(rgba[i + 3]);
            }
        }
        let row_bytes = ((sz + 31) / 32) * 4;
        bmp.extend(std::iter::repeat(0u8).take((row_bytes * sz) as usize));
        images.push((sz, bmp));
    }

    let mut ico = Vec::new();
    ico.extend_from_slice(&0u16.to_le_bytes());
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.extend_from_slice(&(images.len() as u16).to_le_bytes());

    let mut offset = (6 + images.len() * 16) as u32;
    for (sz, data) in &images {
        ico.push(if *sz >= 256 { 0 } else { *sz as u8 });
        ico.push(if *sz >= 256 { 0 } else { *sz as u8 });
        ico.push(0);
        ico.push(0);
        ico.extend_from_slice(&1u16.to_le_bytes());
        ico.extend_from_slice(&32u16.to_le_bytes());
        ico.extend_from_slice(&(data.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for (_, data) in images {
        ico.extend_from_slice(&data);
    }
    ico
}

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
        let ico_path = out_dir.join("app.ico");
        fs::write(&ico_path, build_ico_bytes(&[16, 32, 48, 64]))
            .expect("failed to write app.ico");

        let mut res = winresource::WindowsResource::new();
        res.set_icon(&ico_path.to_string_lossy());
        res.set("ProductName", "AI Quota Tray");
        res.set("FileDescription", "Monitor leve de quota de IA na bandeja do Windows");
        res.set("CompanyName", "João Victor Perin");
        res.set("LegalCopyright", "Copyright (c) 2026 João Victor Perin");
        res.set("OriginalFilename", "AI Quota Tray.exe");
        res.set("InternalName", "ai-quota-tray");
        res.compile().expect("failed to compile Windows resource");
    }
}
