use std::fs;
use std::path::Path;

const SPRITE_24: [&str; 24] = [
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

fn pixel_bgra(ch: char) -> [u8; 4] {
    // Formato BGRA para DIB 32-bit de Windows ICO
    match ch {
        'K' => [24, 13, 9, 255],     // #090D18
        'B' => [43, 24, 17, 255],    // #11182B
        'R' => [248, 189, 56, 255],  // #38BDF8
        'M' => [175, 64, 30, 255],   // #1E40AF
        'W' => [252, 250, 248, 255], // #F8FAFC
        'G' => [252, 211, 125, 255], // #7DD3FC
        _ => [0, 0, 0, 0],
    }
}

fn build_bmp_entry(dim: usize) -> Vec<u8> {
    let mut dib = Vec::new();

    // BITMAPINFOHEADER (40 bytes) — biHeight = 2 * dim en formato ICO
    dib.extend_from_slice(&40u32.to_le_bytes());
    dib.extend_from_slice(&(dim as i32).to_le_bytes());
    dib.extend_from_slice(&((dim * 2) as i32).to_le_bytes());
    dib.extend_from_slice(&1u16.to_le_bytes());
    dib.extend_from_slice(&32u16.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    dib.extend_from_slice(&((dim * dim * 4) as u32).to_le_bytes());
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0i32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());
    dib.extend_from_slice(&0u32.to_le_bytes());

    // Pixeles bottom-up con nearest-neighbor desde 24x24 a dim x dim
    for py in (0..dim).rev() {
        let sy = (py * 24) / dim;
        let row = SPRITE_24[sy].as_bytes();
        for px in 0..dim {
            let sx = (px * 24) / dim;
            dib.extend_from_slice(&pixel_bgra(row[sx] as char));
        }
    }

    // Máscara AND (1 bit por pixel, alineado a 4 bytes)
    let row_bytes = ((dim + 31) / 32) * 4;
    for py in (0..dim).rev() {
        let sy = (py * 24) / dim;
        let row = SPRITE_24[sy].as_bytes();
        let mut mask_row = vec![0u8; row_bytes];
        for px in 0..dim {
            let sx = (px * 24) / dim;
            if row[sx] == b'.' {
                mask_row[px / 8] |= 1 << (7 - (px % 8));
            }
        }
        dib.extend_from_slice(&mask_row);
    }

    dib
}

fn generate_retro_ico(path: &Path) {
    let sizes = [24usize, 48, 96];
    let entries: Vec<(u8, Vec<u8>)> = sizes
        .iter()
        .map(|&d| (d as u8, build_bmp_entry(d)))
        .collect();

    let mut ico = Vec::new();
    ico.extend_from_slice(&0u16.to_le_bytes());
    ico.extend_from_slice(&1u16.to_le_bytes());
    ico.extend_from_slice(&(entries.len() as u16).to_le_bytes());

    let mut offset = 6 + 16 * entries.len() as u32;
    for (dim, data) in &entries {
        ico.push(*dim);
        ico.push(*dim);
        ico.push(0);
        ico.push(0);
        ico.extend_from_slice(&1u16.to_le_bytes());
        ico.extend_from_slice(&32u16.to_le_bytes());
        ico.extend_from_slice(&(data.len() as u32).to_le_bytes());
        ico.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }

    for (_, data) in &entries {
        ico.extend_from_slice(data);
    }

    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::write(path, ico).expect("No se pudo escribir assets/lapidrive.ico");
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");

    let ico_path = Path::new("assets/lapidrive.ico");
    generate_retro_ico(ico_path);

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon(ico_path.to_str().unwrap());
        res.set("ProductName", "LapiDrive");
        res.set("FileDescription", "LapiDrive - Cliente OneDrive ligero en Rust");
        let _ = res.compile();
    }
}
