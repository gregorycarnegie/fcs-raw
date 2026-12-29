//! The photo that the companions' tests are of.

const WIDTH: u32 = 301;
const HEIGHT: u32 = 200;

/// A linear DNG of colours of every kind, some over white, with a profile whose maps and curve
/// change them all.
pub fn dng() -> Vec<u8> {
    dng_with(Vec::new())
}

/// [`dng`] with more in its directory: a tag, its type, a count and the bytes of each.
pub fn dng_with(more: Vec<(u16, u16, usize, Vec<u8>)>) -> Vec<u8> {
    let mut seed = 1u32;
    let mut random = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) as f32 / 65536.0
    };
    let mut strip = Vec::new();
    for i in 0..WIDTH * HEIGHT {
        // Patches of a colour, brighter to the right, with a little noise.
        let (x, y) = (i % WIDTH, i / WIDTH);
        let light = 2f32.powf(x as f32 / WIDTH as f32 * 12.0 - 11.5);
        for c in 0..3 {
            let patch = 0.1 + 0.9 * (((y / 20) * 7 + c * 5) % 11) as f32 / 10.0;
            let v = light * patch * (0.95 + 0.1 * random());
            strip.extend(((v * 65535.0).min(65535.0) as u16).to_le_bytes());
        }
    }
    let short = |tag: u16, v: &[u16]| {
        (
            tag,
            3u16,
            v.len(),
            v.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>(),
        )
    };
    let long = |tag: u16, v: &[u32]| {
        (
            tag,
            4u16,
            v.len(),
            v.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>(),
        )
    };
    let ratio = |tag: u16, v: &[i32]| {
        (
            tag,
            10u16,
            v.len(),
            v.iter()
                .flat_map(|v| [v.to_le_bytes(), 100i32.to_le_bytes()].concat())
                .collect::<Vec<u8>>(),
        )
    };
    let float = |tag: u16, v: &[f32]| {
        (
            tag,
            11u16,
            v.len(),
            v.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>(),
        )
    };
    let mut map = |count: u32| -> Vec<f32> {
        (0..count)
            .flat_map(|_| {
                [
                    30.0 * random() - 15.0,
                    0.7 + 0.6 * random(),
                    0.8 + 0.4 * random(),
                ]
            })
            .collect()
    };
    let mut entries = vec![
        long(254, &[0]),
        long(256, &[WIDTH]),
        long(257, &[HEIGHT]),
        short(258, &[16; 3]),
        short(259, &[1]),
        short(262, &[34892]),
        (271, 2, 5, b"Acme\0".to_vec()),
        (272, 2, 4, b"One\0".to_vec()),
        long(273, &[0]),
        short(274, &[1]),
        short(277, &[3]),
        long(278, &[HEIGHT]),
        long(279, &[strip.len() as u32]),
        (50706, 1, 4, vec![1, 4, 0, 0]),
        (50708, 2, 9, b"Acme One\0".to_vec()),
        ratio(50721, &[80, -10, 5, -20, 110, 10, 0, 20, 70]),
        ratio(50728, &[60, 100, 70]),
        short(50778, &[21]),
        long(50937, &[6, 4, 3]),
        float(50938, &map(72)),
        float(50940, &[0.0, 0.0, 0.2, 0.3, 0.6, 0.8, 1.0, 1.0]),
        long(50981, &[5, 3, 2]),
        float(50982, &map(30)),
        long(51108, &[1]),
    ];
    entries.extend(more);
    entries.sort_by_key(|e| e.0);
    let mut at = 8 + 2 + entries.len() * 12 + 4;
    let mut data: Vec<u8> = Vec::new();
    let place = entries
        .iter()
        .map(|e| e.3.len().next_multiple_of(2))
        .filter(|&n| n > 4)
        .sum::<usize>()
        + at;
    let strips = entries.iter_mut().find(|e| e.0 == 273).unwrap();
    strips.3 = (place as u32).to_le_bytes().to_vec();
    let mut out = b"II*\0\x08\0\0\0".to_vec();
    out.extend((entries.len() as u16).to_le_bytes());
    for (tag, kind, count, bytes) in entries {
        out.extend(tag.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend((count as u32).to_le_bytes());
        let mut field = bytes;
        if field.len() > 4 {
            field.resize(field.len().next_multiple_of(2), 0);
            data.extend(&field);
            let here = at as u32;
            at += field.len();
            field = here.to_le_bytes().to_vec();
        }
        field.resize(4, 0);
        out.extend(field);
    }
    out.extend([0; 4]);
    out.extend(data);
    out.extend(strip);
    out
}
