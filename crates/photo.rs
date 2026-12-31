//! The photo that the companions' tests are of.

/// A linear DNG of colours of every kind, some over white, with a profile whose maps and curve
/// change them all.
pub fn dng() -> Vec<u8> {
    dng_with(Vec::new())
}

/// [`dng`] with more in its directory: a tag, its type, a count and the bytes of each.
pub fn dng_with(more: Vec<Entry>) -> Vec<u8> {
    dng_of(301, 200, more)
}

/// [`dng_with`], `width` by `height`.
pub fn dng_of(width: u32, height: u32, more: Vec<Entry>) -> Vec<u8> {
    let mut seed = 1u32;
    let mut random = || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 16) as f32 / 65536.0
    };
    let mut strip = Vec::new();
    for i in 0..width * height {
        // Patches of a colour, brighter to the right, with a little noise.
        let (x, y) = (i % width, i / width);
        let light = 2f32.powf(x as f32 / width as f32 * 12.0 - 11.5);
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
    let mut map = |count: u32, saturations: u32| -> Vec<f32> {
        (0..count)
            .flat_map(|i| {
                let [hue, saturation, value] = [random(), random(), random()];
                // Greys have to stay as bright: their hue is no more than rounding.
                let grey = i % saturations == 0;
                [
                    30.0 * hue - 15.0,
                    0.7 + 0.6 * saturation,
                    if grey { 1.0 } else { 0.8 + 0.4 * value },
                ]
            })
            .collect()
    };
    let mut entries = vec![
        long(254, &[0]),
        long(256, &[width]),
        long(257, &[height]),
        short(258, &[16; 3]),
        short(259, &[1]),
        short(262, &[34892]),
        (271, 2, 5, b"Acme\0".to_vec()),
        (272, 2, 4, b"One\0".to_vec()),
        long(273, &[0]),
        short(274, &[1]),
        short(277, &[3]),
        long(278, &[height]),
        long(279, &[strip.len() as u32]),
        (50706, 1, 4, vec![1, 4, 0, 0]),
        (50708, 2, 9, b"Acme One\0".to_vec()),
        ratio(50721, &[80, -10, 5, -20, 110, 10, 0, 20, 70]),
        ratio(50728, &[60, 100, 70]),
        short(50778, &[21]),
        long(50937, &[6, 4, 3]),
        float(50938, &map(72, 4)),
        float(50940, &[0.0, 0.0, 0.2, 0.3, 0.6, 0.8, 1.0, 1.0]),
        long(50981, &[5, 3, 2]),
        float(50982, &map(30, 3)),
        long(51108, &[1]),
    ];
    entries.extend(more);
    file(entries, &strip)
}

/// A tag, its type, a count and the bytes of each.
type Entry = (u16, u16, usize, Vec<u8>);

/// A TIFF of one directory, with `strip` where tag 273 says.
fn file(mut entries: Vec<Entry>, strip: &[u8]) -> Vec<u8> {
    entries.sort_by_key(|e| e.0);
    let mut at = 8 + 2 + entries.len() * 12 + 4;
    let mut data: Vec<u8> = Vec::new();
    let place = entries
        .iter()
        .map(|e| e.3.len().next_multiple_of(2))
        .filter(|&n| n > 4)
        .sum::<usize>()
        + at;
    if let Some(strips) = entries.iter_mut().find(|e| e.0 == 273) {
        strips.3 = (place as u32).to_le_bytes().to_vec();
    }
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

/// A camera profile for [`dng`]'s camera, called House, which is redder than its own.
#[allow(dead_code, reason = "not for every test")]
pub fn dcp() -> Vec<u8> {
    let matrix = [130, -10, 5, -20, 110, 10, 0, 20, 70];
    let matrix = matrix.map(|v: i32| [v.to_le_bytes(), 100i32.to_le_bytes()].concat());
    let mut made = file(
        vec![
            (50708, 2, 9, b"Acme One\0".to_vec()),
            (50721, 10, 9, matrix.concat()),
            (50778, 3, 1, vec![21, 0]),
            (50936, 2, 6, b"House\0".to_vec()),
        ],
        &[],
    );
    made[2..4].copy_from_slice(b"RC");
    made
}

/// A lens as Lensfun's database has it.
#[allow(dead_code, reason = "not for every test")]
pub const LENSFUN: &str = r#"<lensdatabase version="2"><lens><maker>Maker</maker><model>Zoom</model>
<cropfactor>1</cropfactor><calibration><distortion model="ptlens" focal="35" a="0.01" b="-0.03" c="0.02"/>
<vignetting model="pa" focal="35" aperture="4" distance="1000" k1="-0.5" k2="0.1" k3="0"/>
</calibration></lens></lensdatabase>
"#;

/// A lookup table that turns the colours around.
#[allow(dead_code, reason = "not for every test")]
pub const CUBE: &str = "LUT_3D_SIZE 2\n0 0 0\n0 1 0\n0 0 1\n0 1 1\n1 0 0\n1 1 0\n1 0 1\n1 1 1\n";
