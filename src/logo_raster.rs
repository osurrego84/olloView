// Logo de olloView («doble o»): un aro y una «o» amarilla con pupila que mira.
// Solo usa la biblioteca estándar porque también lo usa build.rs para crear el ícono del .exe.
//
// Geometría en una caja de 64×64 (igual que el SVG de diseño):
//   aro:    centro (24, 32), radio 17, grosor 7
//   disco:  centro (42, 32), radio 17, amarillo #FDDA24 (encima del aro)
//   pupila: centro (42, 32), radio 6, negro #2C2A29

pub const YELLOW: [u8; 3] = [253, 218, 36];
pub const INK: [u8; 3] = [44, 42, 41];
pub const RING: (f32, f32, f32, f32) = (24.0, 32.0, 17.0, 7.0);
pub const DISC: (f32, f32, f32) = (42.0, 32.0, 17.0);
pub const PUPIL: f32 = 6.0;

/// Color (RGBA, sin premultiplicar) de un punto de la caja de 64×64.
/// `halo`: borde blanco alrededor del aro para que se vea en barras de tareas oscuras.
fn sample(x: f32, y: f32, halo: bool) -> [f32; 4] {
    let mut c = [0.0, 0.0, 0.0, 0.0];
    let mut over = |rgb: [u8; 3], a: f32| {
        let a = a.clamp(0.0, 1.0);
        for i in 0..3 {
            c[i] = c[i] * (1.0 - a) + rgb[i] as f32 / 255.0 * a;
        }
        c[3] = c[3] * (1.0 - a) + a;
    };
    let (rx, ry, rr, rw) = RING;
    let d_ring = ((x - rx).powi(2) + (y - ry).powi(2)).sqrt();
    if halo && (d_ring - rr).abs() <= rw / 2.0 + 2.5 {
        over([255, 255, 255], 1.0);
    }
    if (d_ring - rr).abs() <= rw / 2.0 {
        over(INK, 1.0);
    }
    let (dx, dy, dr) = DISC;
    let d_disc = ((x - dx).powi(2) + (y - dy).powi(2)).sqrt();
    if halo && d_disc <= dr + 2.5 && d_disc > dr {
        over([255, 255, 255], 1.0);
    }
    if d_disc <= dr {
        over(YELLOW, 1.0);
    }
    if d_disc <= PUPIL {
        over(INK, 1.0);
    }
    c
}

/// Imagen RGBA de `size`×`size` con suavizado (4×4 muestras por píxel).
pub fn rgba(size: u32, halo: bool) -> Vec<u8> {
    const N: u32 = 4;
    let scale = 64.0 / size as f32;
    let mut out = Vec::with_capacity((size * size * 4) as usize);
    for py in 0..size {
        for px in 0..size {
            let mut acc = [0.0f32; 4];
            for sy in 0..N {
                for sx in 0..N {
                    let x = (px as f32 + (sx as f32 + 0.5) / N as f32) * scale;
                    let y = (py as f32 + (sy as f32 + 0.5) / N as f32) * scale;
                    let s = sample(x, y, halo);
                    // Promedio con alfa premultiplicado para bordes limpios.
                    for i in 0..3 {
                        acc[i] += s[i] * s[3];
                    }
                    acc[3] += s[3];
                }
            }
            let n = (N * N) as f32;
            let a = acc[3] / n;
            for i in 0..3 {
                let v = if acc[3] > 0.0 { acc[i] / acc[3] } else { 0.0 };
                out.push((v * 255.0).round() as u8);
            }
            out.push((a * 255.0).round() as u8);
        }
    }
    out
}

/// Archivo .ico con varias resoluciones (mapas de bits de 32 bits). Lo usa build.rs.
#[cfg_attr(not(test), allow(dead_code))]
pub fn ico(sizes: &[u32]) -> Vec<u8> {
    let images: Vec<Vec<u8>> = sizes.iter().map(|&s| dib(s, &rgba(s, true))).collect();
    let mut out = vec![];
    out.extend(0u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend((sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (&s, img) in sizes.iter().zip(&images) {
        let dim = if s >= 256 { 0 } else { s as u8 };
        out.extend([dim, dim, 0, 0]);
        out.extend(1u16.to_le_bytes());
        out.extend(32u16.to_le_bytes());
        out.extend((img.len() as u32).to_le_bytes());
        out.extend(offset.to_le_bytes());
        offset += img.len() as u32;
    }
    for img in images {
        out.extend(img);
    }
    out
}

/// Imagen de un .ico: cabecera BITMAPINFOHEADER, píxeles BGRA de abajo arriba y máscara AND.
#[cfg_attr(not(test), allow(dead_code))]
fn dib(size: u32, rgba: &[u8]) -> Vec<u8> {
    let mask_row = size.div_ceil(32) * 4;
    let mut out = vec![];
    out.extend(40u32.to_le_bytes());
    out.extend((size as i32).to_le_bytes());
    out.extend((size as i32 * 2).to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(32u16.to_le_bytes());
    out.extend([0u8; 24]);
    for y in (0..size).rev() {
        for x in 0..size {
            let i = ((y * size + x) * 4) as usize;
            out.extend([rgba[i + 2], rgba[i + 1], rgba[i], rgba[i + 3]]);
        }
    }
    out.extend(vec![0u8; (mask_row * size) as usize]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icono_valido() {
        let data = ico(&[16, 32, 256]);
        assert_eq!(&data[0..6], &[0, 0, 1, 0, 3, 0]);
        let img = rgba(64, false);
        let px = |x: usize, y: usize| &img[(y * 64 + x) * 4..(y * 64 + x) * 4 + 4];
        assert_eq!(px(0, 0)[3], 0, "esquina transparente");
        assert_eq!(&px(42, 32)[..3], &INK, "pupila");
        assert_eq!(&px(52, 32)[..3], &YELLOW, "disco amarillo");
        assert_eq!(&px(7, 32)[..3], &INK, "aro");
        // Vista previa para revisar el diseño: OLLOVIEW_LOGO_PNG=ruta.png cargo test icono
        if let Ok(path) = std::env::var("OLLOVIEW_LOGO_PNG") {
            let big = rgba(256, true);
            image::save_buffer(path, &big, 256, 256, image::ColorType::Rgba8).unwrap();
        }
    }
}
