//! Opt-in: `FCS_RAW_CORPUS=<dir>` measures [`Rendering::Neutral`]'s colours on photos of
//! ColorChecker charts, which no matrix here was fitted to, under the lights they were taken in.
//! docs/COLOR.md has the results.

#[path = "../../tests/required/mod.rs"]
pub(super) mod required;

use super::*;
use crate::develop::color;

/// The chart's published colours, dark skin to black, in CIE Lab under D50: those of charts made
/// before November 2014, from which later ones differ by about 1.
const CHART: [[f32; 3]; 24] = [
    [37.986, 13.555, 14.059],
    [65.711, 18.130, 17.810],
    [49.927, -4.880, -21.925],
    [43.139, -13.095, 21.905],
    [55.112, 8.844, -25.399],
    [70.719, -33.397, -0.199],
    [62.661, 36.067, 57.096],
    [40.020, 10.410, -45.964],
    [51.124, 48.239, 16.248],
    [30.325, 22.976, -21.587],
    [72.532, -23.709, 57.255],
    [71.941, 19.363, 67.857],
    [28.778, 14.179, -50.297],
    [55.261, -38.342, 31.370],
    [42.101, 53.378, 28.190],
    [81.733, 4.039, 79.819],
    [51.935, 49.986, -14.574],
    [51.038, -28.631, -28.638],
    [96.539, -0.425, 1.186],
    [81.257, -0.638, -0.335],
    [66.766, -0.734, -0.504],
    [50.867, -0.153, -0.270],
    [35.656, -0.421, -1.231],
    [20.461, -0.079, -0.973],
];

/// Photos, and where the middles of dark skin, bluish green, black and white are in them,
/// upright and 1000 pixels long.
#[rustfmt::skip]
const PHOTOS: &[(&str, [[f64; 2]; 4])] = &[
    ("Canon/EOS 5D/Canon - EOS 5D - RAW (3_2).CR2", [[564.0, 458.0], [555.0, 151.0], [736.0, 149.0], [744.0, 452.0]]),
    ("Canon/EOS-1D X/Canon - EOS-1D X - RAW (3_2).CR2", [[355.0, 259.0], [630.0, 257.0], [631.0, 424.0], [357.0, 425.0]]),
    ("Canon/PowerShot G6/Canon - PowerShot G6 - RAW (4_3).CRW", [[332.0, 434.0], [660.0, 434.0], [663.0, 628.0], [332.0, 629.0]]),
    ("Fujifilm/GFX 100/Fujifilm - GFX 100 - 14bit 14bit compressed (4_3).RAF", [[186.0, 226.0], [599.0, 223.0], [604.0, 465.0], [187.0, 471.0]]),
    ("Fujifilm/GFX 100/Fujifilm - GFX 100 - 16bit 16bit uncompressed (4_3).RAF", [[223.0, 214.0], [639.0, 211.0], [642.0, 458.0], [223.0, 461.0]]),
    ("Fujifilm/GFX100 II/Fujifilm - GFX100 II - 14bit 14bit compressed (4_3).RAF", [[386.0, 284.0], [692.0, 286.0], [693.0, 469.0], [386.0, 468.0]]),
    ("Fujifilm/X-T4/Fujifilm - X-T4 - 14bit 14bit compressed (3_2).RAF", [[507.0, 453.0], [503.0, 223.0], [644.0, 222.0], [644.0, 453.0]]),
    ("Fujifilm/X100S/Fujifilm - X100S - 14bit 14bit uncompressed (3_2).RAF", [[358.0, 241.0], [627.0, 242.0], [624.0, 402.0], [358.0, 402.0]]),
    ("Hasselblad/H6D-100c/Hasselblad - H6D-100c - 16bit (4_3).fff", [[273.0, 187.0], [674.0, 205.0], [670.0, 437.0], [258.0, 420.0]]),
    ("Nikon/D2H/Nikon - D2H - 12bit 12bit compressed (Lossy (type 1)) (3_2).NEF", [[301.0, 231.0], [684.0, 222.0], [686.0, 443.0], [311.0, 455.0]]),
    ("Nikon/D800E/Nikon - D800E - 14bit 14bit compressed (Lossless) (3_2).NEF", [[561.0, 453.0], [562.0, 235.0], [693.0, 236.0], [694.0, 454.0]]),
    ("Olympus/E-M5 Mark II/Olympus - E-M5 Mark II - 16bit 16bit _high-res_ (4_3).ORF", [[601.0, 585.0], [601.0, 171.0], [851.0, 170.0], [853.0, 585.0]]),
    ("Olympus/E-M5 Mark III/Olympus - E-M5 Mark III - 16bit (4_3).ORF", [[587.0, 530.0], [587.0, 205.0], [783.0, 204.0], [783.0, 531.0]]),
    ("Panasonic/DC-G9/Panasonic - DC-G9 - 16_9.RW2", [[583.0, 523.0], [580.0, 215.0], [763.0, 214.0], [769.0, 522.0]]),
    ("Phase One/IQ3 100MP Trichr/Phase One - IQ3 100MP Trichr - Unknown (8) (4_3).IIQ", [[301.0, 235.0], [671.0, 251.0], [668.0, 465.0], [288.0, 449.0]]),
    ("Samsung/NX100/Samsung - NX100 - 12bit (3_2).SRW", [[180.0, 147.0], [805.0, 147.0], [806.0, 518.0], [182.0, 519.0]]),
    ("Sony/DSC-RX100M2/Sony - DSC-RX100M2 - 12bit 12bit compressed (3_2).ARW", [[437.0, 380.0], [684.0, 381.0], [684.0, 531.0], [434.0, 528.0]]),
    ("Sony/DSC-RX100M6/Sony - DSC-RX100M6 - 12bit 12bit compressed (16_9).arw", [[589.0, 510.0], [589.0, 219.0], [763.0, 219.0], [763.0, 510.0]]),
    ("Sony/DSC-RX1RM2/Sony - DSC-RX1RM2 - 14bit 14bit compressed (3_2).ARW", [[256.0, 152.0], [793.0, 155.0], [778.0, 463.0], [261.0, 462.0]]),
    ("Sony/DSC-RX1RM2/Sony - DSC-RX1RM2 - 14bit 14bit uncompressed (3_2).ARW", [[286.0, 194.0], [719.0, 188.0], [716.0, 449.0], [288.0, 446.0]]),
    ("Sony/ILCE-7M2/Sony - ILCE-7M2 - 12bit 12bit compressed (3_2).arw", [[416.0, 287.0], [592.0, 288.0], [591.0, 394.0], [415.0, 392.0]]),
    ("Sony/ILCE-7RM3/Sony - ILCE-7RM3 - 12bit 12bit compressed (3_2).ARW", [[552.0, 492.0], [554.0, 194.0], [732.0, 195.0], [732.0, 493.0]]),
    ("Nikon/1 V3/Nikon - 1 V3 - 12bit 12bit compressed (Lossy (type 2)) (3_2).NEF", [[586.0, 481.0], [585.0, 108.0], [812.0, 105.0], [814.0, 478.0]]),
    ("Panasonic/DMC-GH2/Panasonic - DMC-GH2 - 4_3.RW2", [[355.0, 149.0], [356.0, 491.0], [154.0, 491.0], [150.0, 149.0]]),
];

/// The middle of patch `n` between its chart's corner patches, in perspective.
fn middle(corners: &[[f64; 2]; 4], n: usize) -> [f64; 2] {
    let [a, b, c, d] = *corners;
    let (u, v) = ((n % 6) as f64 / 5.0, (n / 6) as f64 / 3.0);
    // The projective map of the unit square to the corners (Heckbert 1989).
    let s = [0, 1].map(|k| a[k] - b[k] + c[k] - d[k]);
    let (p, q) = ([0, 1].map(|k| b[k] - c[k]), [0, 1].map(|k| d[k] - c[k]));
    let det = p[0] * q[1] - q[0] * p[1];
    let g = (s[0] * q[1] - q[0] * s[1]) / det;
    let h = (p[0] * s[1] - s[0] * p[1]) / det;
    [0, 1].map(|k| {
        let (x, y) = (b[k] - a[k] + g * b[k], d[k] - a[k] + h * d[k]);
        (x * u + y * v + a[k]) / (g * u + h * v + 1.0)
    })
}

#[test]
fn charts_come_out_in_their_published_colours() {
    let Some(dir) = required::folder("FCS_RAW_CORPUS") else {
        return;
    };
    // By the maker's typical colours, then by the camera's own where they were measured.
    let (mut medians, mut own) = (Vec::new(), Vec::new());
    for (name, corners) in PHOTOS {
        for measured_colors in [0, 1] {
            let raw = crate::decode(&std::fs::read(dir.join(name)).unwrap());
            let raw = raw.unwrap();
            let mut params = DevelopParams {
                rendering: Rendering::Neutral,
                measured_colors,
                ..Default::default()
            };
            // A third of a patch about its middle.
            let across = [0, 1].map(|k| corners[1][k] - corners[0][k]);
            let half = across[0].hypot(across[1]) / 5.0 * 0.15;
            let frame = Frame::new(&raw, &params.frame, Some(1000));
            // White balance from the grey of N6.5, on the sensor.
            let [x, y] = middle(corners, 20);
            let one = frame.corrected(frame.upright(x - half, y - half));
            let two = frame.corrected(frame.upright(x + half, y + half));
            let low = [0, 1].map(|k| one[k].min(two[k]) as u32);
            let size = [0, 1].map(|k| (one[k] - two[k]).abs() as u32);
            params.white_balance = grey_card(&raw, (low[0], low[1], size[0], size[1])).unwrap();
            let light = white::balance(
                &raw,
                raw.profile.as_ref(),
                raw.xyz_to_cam,
                params.white_balance,
            )
            .unwrap()
            .xy
            .map(white::temperature_and_tint);
            let editor = Editor::new(&raw);
            let used = editor.profile_used(&params).unwrap().source;
            if measured_colors == 1 && used != crate::ColorSource::Measured {
                continue;
            }
            let view = View::fit(1000).space(ColorSpace::LinearProPhoto);
            let picture = editor
                .render_linear(&params, &view, &Control::default())
                .unwrap();
            let patch = |n: usize| {
                let [x, y] = middle(corners, n);
                let (mut sum, mut count) = ([0.0f32; 3], 0.0);
                for y in (y - half) as usize..=(y + half) as usize {
                    for x in (x - half) as usize..=(x + half) as usize {
                        let at = (y * picture.width + x) * 3;
                        for c in 0..3 {
                            sum[c] += picture.pixels[at + c];
                        }
                        count += 1.0;
                    }
                }
                color::apply(&color::XYZ_D50_FROM_PROPHOTO, sum.map(|v| v / count))
            };
            // N5 as bright as it should be.
            let gain = ((CHART[21][0] + 16.0) / 116.0).powi(3) / patch(21)[1];
            let off: Vec<f32> = (0..24)
                .map(|n| {
                    let lab = color::lab(patch(n).map(|v| v * gain), color::D50);
                    color::delta_e(lab, CHART[n])
                })
                .collect();
            let mut sorted = off.clone();
            sorted.sort_by(f32::total_cmp);
            let (median, worst) = ((sorted[11] + sorted[12]) / 2.0, sorted[23]);
            let limits = [(5.5, 16.0), (3.0, 8.0)][measured_colors as usize];
            assert!(
                median < limits.0 && worst < limits.1,
                "{name}: {median} {worst}"
            );
            let worst_at = off.iter().position(|v| *v == worst).unwrap() + 1;
            let (kelvin, tint) = light.unwrap();
            let skin = (off[0] + off[1]) / 2.0;
            let camera = raw.shot.model.clone().unwrap_or_default();
            println!(
                "| {camera} | {used:?} | {kelvin:.0} K, {tint:+.0} | {median:.1} | {worst:.1} ({worst_at}) | {skin:.1} |"
            );
            [&mut medians, &mut own][measured_colors as usize].push(median);
        }
    }
    for (all, most) in [(medians, 3.2), (own, 2.0)] {
        let mut all = all;
        all.sort_by(f32::total_cmp);
        assert!(all[all.len() / 2] < most, "{all:?}");
    }
}
