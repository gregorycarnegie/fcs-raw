// The last stages of a render: `Look::pixel` in look.rs, in the same order. The numbers' places
// are put before this by stage.rs.

@group(0) @binding(0) var<storage, read> light: array<f32>;
@group(0) @binding(1) var<storage, read> places: array<f32>;
@group(0) @binding(2) var<storage, read> weights: array<f32>;
@group(0) @binding(3) var<storage, read> around: array<f32>;
@group(0) @binding(4) var<storage, read> n: array<f32>;
@group(0) @binding(5) var<storage, read_write> made: array<u32>;

fn three(at: u32) -> vec3f { return vec3f(n[at], n[at + 1u], n[at + 2u]); }
fn whole(at: u32) -> u32 { return u32(n[at]); }
fn through(at: u32, v: vec3f) -> vec3f {
    return vec3f(dot(three(at), v), dot(three(at + 3u), v), dot(three(at + 6u), v));
}
fn smooth3(v: f32) -> f32 {
    let t = clamp(v, 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}
fn encode(v: f32) -> f32 {
    if (v <= 0.0031308) { return 12.92 * v; }
    return 1.055 * pow(v, 1.0 / 2.4) - 0.055;
}
fn decode(v: f32) -> f32 {
    if (v <= 0.04045) { return v / 12.92; }
    return pow((v + 0.055) / 1.055, 2.4);
}
// The table of `last` + 1 numbers from `at` on, at `x` of 0 to `last`.
fn between(at: u32, last: f32, x: f32) -> f32 {
    let v = clamp(x, 0.0, last);
    let i = min(u32(v), u32(last) - 1u);
    let a = n[at + i];
    return a + (n[at + i + 1u] - a) * (v - f32(i));
}
fn turned(v: f32) -> f32 { return v - 360.0 * floor(v / 360.0); }

// Oklab.
fn lab(c: vec3f) -> vec3f {
    let lms = vec3f(
        dot(vec3f(0.41222146, 0.53633255, 0.051445995), c),
        dot(vec3f(0.2119035, 0.6806995, 0.10739696), c),
        dot(vec3f(0.08830246, 0.28171885, 0.6299787), c));
    let r = sign(lms) * pow(abs(lms), vec3f(1.0 / 3.0));
    return vec3f(
        dot(vec3f(0.21045426, 0.7936178, -0.004072047), r),
        dot(vec3f(1.9779985, -2.4285922, 0.4505937), r),
        dot(vec3f(0.025904037, 0.78277177, -0.80867577), r));
}
fn from_lab(c: vec3f) -> vec3f {
    let r = vec3f(
        c.x + 0.39633778 * c.y + 0.21580376 * c.z,
        c.x - 0.105561346 * c.y - 0.06385417 * c.z,
        c.x - 0.08948418 * c.y - 1.2914855 * c.z);
    let lms = r * r * r;
    return vec3f(
        dot(vec3f(4.0767417, -3.3077116, 0.23096994), lms),
        dot(vec3f(-1.268438, 2.6097574, -0.3413194), lms),
        dot(vec3f(-0.0041960863, -0.7034186, 1.7076147), lms));
}
// Degrees and chroma. `atan2` of two zeros is left open by WGSL, and DirectX has it roughly only: the
// second term is what it left out.
fn hue(c: vec3f) -> vec2f {
    let chroma = length(c.yz);
    if (chroma == 0.0) { return vec2f(0.0); }
    let first = atan2(c.z, c.y);
    let left = (c.z * cos(first) - c.y * sin(first)) / chroma;
    return vec2f(turned(degrees(first + left)), chroma);
}

struct Around { fine: vec2f, coarse: vec2f, clear: vec2f, colour: vec2f }

fn known(x: u32, y: u32) -> array<vec4f, 2> {
    let at = (y * whole(GUIDE_SIZE) + x) * 8u;
    return array<vec4f, 2>(
        vec4f(around[at], around[at + 1u], around[at + 2u], around[at + 3u]),
        vec4f(around[at + 4u], around[at + 5u], around[at + 6u], around[at + 7u]));
}
fn surroundings(source: vec2f) -> Around {
    let size = vec2u(whole(GUIDE_SIZE), whole(GUIDE_SIZE + 1u));
    let last = vec2f(size) - 1.0;
    let v = min(max(source / n[GUIDE_STEP] - 0.5, vec2f(0.0)), last);
    let i = min(vec2u(v), max(size, vec2u(2u)) - 2u);
    let f = v - vec2f(i);
    let j = min(i + 1u, size - 1u);
    let a = known(i.x, i.y);
    let b = known(j.x, i.y);
    let c = known(i.x, j.y);
    let d = known(j.x, j.y);
    let one = mix(mix(a[0], b[0], f.x), mix(c[0], d[0], f.x), f.y);
    let two = mix(mix(a[1], b[1], f.x), mix(c[1], d[1], f.x), f.y);
    return Around(one.xy, one.zw, two.xy, two.zw);
}

// Clipped highlights cut or made up.
fn unclipped(q: vec3f, colour: vec2f) -> vec3f {
    let how = whole(HIGHLIGHTS);
    if (how == 0u) { return q; }
    if (how == 1u) { return min(q, vec3f(1.0)); }
    let least = CLIPPING.x;
    let span = CLIPPING.y - CLIPPING.x;
    let share = q / three(CLIPS);
    let clipped = clamp((share - least) / span, vec3f(0.0), vec3f(1.0));
    if (how == 2u) {
        let others = (q.yzx + q.zxy) / 2.0;
        let own = q + clipped * max(others - q, vec3f(0.0));
        let top = max(max(max(own.x, own.y), own.z), 0.0);
        let all = min(min(clipped.x, clipped.y), clipped.z);
        return own + all * (top - own);
    }
    if (all(clipped == vec3f(0.0))) { return q; }
    let ratio = three(RATIO);
    let over = exp2(vec3f(colour.x, 0.0, colour.y)) * ratio / ratio.y;
    let by = max(1.0 - clipped, vec3f(1e-4));
    let green = dot(by, q / over) / (by.x + by.y + by.z);
    let own = min(green * over, 2.0 * q);
    let now = q + clipped * max(own - q, vec3f(0.0));
    let top = max(max(max(now.x, now.y), now.z), 0.0);
    let low = min(min(min(share.x, share.y), share.z), 1.0);
    let all = smooth3((low - (least - 0.1)) / (span + 0.1));
    return now + all * (top - now);
}

// A hue, saturation and value map: its place, its divisions, and whether value is encoded.
fn mapped(map: u32, own: vec3f) -> vec3f {
    let at = whole(map);
    if (at == 0u) { return own; }
    let c = max(own, vec3f(0.0));
    let v = max(max(c.x, c.y), c.z);
    let low = min(min(c.x, c.y), c.z);
    let span = v - low;
    var h = 0.0;
    var s = 0.0;
    if (span > 0.0) {
        if (v == c.x) { h = (c.y - c.z) / span; }
        else if (v == c.y) { h = 2.0 + (c.z - c.x) / span; }
        else { h = 4.0 + (c.x - c.y) / span; }
        if (h < 0.0) { h += 6.0; }
        s = span / v;
    }
    let hd = whole(map + 1u);
    let sd = whole(map + 2u);
    let vd = whole(map + 3u);
    let encoded = n[map + 4u] > 0.0;
    let hs = h * f32(hd) / 6.0;
    let h0 = min(u32(hs), hd - 1u);
    let h1 = (h0 + 1u) % hd;
    let hf = hs - f32(h0);
    let ss = s * f32(sd - 1u);
    let s0 = min(u32(ss), sd - 2u);
    let sf = ss - f32(s0);
    var v0 = 0u;
    var vf = 0.0;
    if (vd > 1u) {
        var vs = min(v, 1.0);
        if (encoded) { vs = encode(vs); }
        vs *= f32(vd - 1u);
        v0 = min(u32(vs), vd - 2u);
        vf = vs - f32(v0);
    }
    var e = vec3f(0.0);
    for (var k = 0u; k < 8u; k++) {
        let far = vec3u(k >> 2u, (k >> 1u) & 1u, k & 1u) == vec3u(1u);
        let w = select(1.0 - vf, vf, far.x) * select(1.0 - hf, hf, far.y) * select(1.0 - sf, sf, far.z);
        if (w > 0.0) {
            let row = (v0 + select(0u, 1u, far.x)) * hd + select(h0, h1, far.y);
            e += w * three(at + (row * sd + s0 + select(0u, 1u, far.z)) * 3u);
        }
    }
    var value = v * e.z;
    if (encoded && vd > 1u) { value = decode(encode(v) * e.z); }
    // Back from hue in sixths of the circle.
    let sat = min(s * e.y, 1.0);
    var turn = h + e.x / 60.0;
    turn -= 6.0 * floor(turn / 6.0);
    let k = abs(vec3f(turn - 3.0, turn - 2.0, turn - 4.0));
    let shape = clamp(vec3f(k.x - 1.0, 2.0 - k.y, 2.0 - k.z), vec3f(0.0), vec3f(1.0));
    return value * (1.0 - sat * (1.0 - shape)) + min(own, vec3f(0.0));
}
fn profiled(q: vec3f) -> vec3f { return mapped(MAP, through(TO_PROPHOTO, q)); }

fn lit(c: vec3f) -> f32 { return dot(vec3f(0.288071, 0.711843, 0.000086), c); }

// The tone's own table and that of the surroundings, one after the other.
fn raised_by(at: u32, own: f32, surround: f32) -> f32 {
    let x = (vec2f(own, surround) - log2(0.18) + 16.0) * 16.0;
    return between(at, TONE_LAST, x.x) + between(at + TONE_SIZE, TONE_LAST, x.y);
}

fn beyond(past: f32, feather: f32) -> f32 {
    if (feather > 0.0) { return 1.0 - smooth3(past / feather); }
    return select(0.0, 1.0, past <= 0.0);
}
// How much of local edit `at` the shapes give pixel `i`: `Ready::place` in mask.rs.
fn covered(at: u32, i: u32) -> f32 {
    let own = whole(at + 22u);
    if (own > 0u) { return weights[i * whole(WEIGHTS) + own - 1u]; }
    let first = whole(at + 20u);
    let count = whole(at + 21u);
    if (count == 0u) { return 1.0; }
    let here = vec2f(places[5u * i + 3u], places[5u * i + 4u]) * vec2f(n[SIDES], n[SIDES + 1u]);
    var w = select(1.0, 0.0, n[first] == 0.0);
    for (var k = 0u; k < count; k++) {
        let s = first + k * SHAPE;
        let away = here - vec2f(n[s + 2u], n[s + 3u]);
        let size = vec2f(n[s + 4u], n[s + 5u]);
        var v = 0.0;
        if (n[s + 1u] == 0.0) {
            let length = dot(size, size);
            if (length > 0.0) { v = 1.0 - smooth3(dot(away, size) / length); }
        } else {
            let sin = n[s + 6u];
            let cos = n[s + 7u];
            let far = length(vec2f(away.x * cos + away.y * sin, away.y * cos - away.x * sin) / size);
            let feather = n[s + 8u];
            if (feather > 0.0) { v = smooth3((1.0 - far) / feather); }
            else { v = select(0.0, 1.0, far < 1.0); }
        }
        let join = n[s];
        if (join == 0.0) { w = max(w, v); }
        else if (join == 1.0) { w = min(w, 1.0 - v); }
        else { w = min(w, v); }
    }
    return w;
}
// The part of local edit `at` that pixel `i` gets.
fn weight(at: u32, i: u32, luminance: f32, seen: vec2f) -> f32 {
    var w = covered(at, i);
    let bright = at + 10u;
    if (n[bright] > 0.0) {
        var past = n[bright + 1u] - luminance;
        if (n[bright + 2u] < 1.0) { past = max(past, luminance - n[bright + 2u]); }
        w *= beyond(past, n[bright + 3u]);
    }
    let own = at + 14u;
    if (n[own] > 0.0) {
        let turn = turned(seen.x - n[own + 1u]);
        w *= beyond(min(turn, 360.0 - turn) - n[own + 2u], n[own + 3u]) * smooth3(seen.y / 0.04);
    }
    if (n[at + 8u] > 0.0) { w = 1.0 - w; }
    return w * n[at + 9u];
}

fn sigmoid(v: f32) -> f32 {
    let s = SIGMOID;
    let ev = log2(max(v, 1e-9) / 0.18);
    let x = clamp((ev - n[s]) / n[s + 1u], 0.0, 1.0);
    // Black and white are the editor's own, not to within what `pow` leaves of them: a strong colour or
    // a steep curve makes much of that.
    if (x <= 0.0) { return n[s + 9u]; }
    if (x >= 1.0) { return n[s + 10u]; }
    let away = n[s + 4u] * (x - n[s + 2u]);
    let end = s + select(5u, 7u, away > 0.0);
    let reach = n[end];
    let power = n[end + 1u];
    let u = abs(away) / reach;
    var bent = 0.0;
    if (u > 0.0) { bent = reach * u / pow(1.0 + pow(u, power), 1.0 / power); }
    return decode(clamp(n[s + 3u] + select(-bent, bent, away > 0.0), 0.0, 1.0));
}
// The curve up to where it is left for a display brighter than white: `Hdr::map` in tone.rs.
fn brighter(v: f32) -> f32 {
    let start = n[HDR];
    if (v <= start) {
        let at = whole(TONE_CURVE_AT);
        if (at == 0u) { return v; }
        return between(at, n[TONE_CURVE_LAST], clamp(v, 0.0, 1.0) * n[TONE_CURVE_LAST]);
    }
    let room = n[HDR + 3u];
    let most = n[HDR + 4u];
    let t = min(n[HDR + 2u] * (v - start) / room, most);
    return n[HDR + 1u] + room * t * (1.0 + t / (most * most)) / (1.0 + t);
}
fn for_hdr(own: vec3f) -> vec3f {
    let c = max(own, vec3f(0.0));
    let least = min(min(c.x, c.y), c.z);
    let most = max(max(c.x, c.y), c.z);
    let low = brighter(least);
    if (most <= least) { return vec3f(low); }
    return low + (brighter(most) - low) * (c - least) / (most - least);
}
fn displayed(c: vec3f, how: u32) -> vec3f {
    if (how == 2u) {
        let own = lit(c);
        if (own <= 1e-9) { return vec3f(0.0); }
        let to = sigmoid(own);
        let ev = log2(own / 0.18);
        let kept = 1.0 - n[FILM + 1u] * smooth3(ev / n[FILM]);
        let out = to + (c / own * to - to) * kept;
        let most = max(max(max(out.x, out.y), out.z), 0.0);
        let least = min(min(min(out.x, out.y), out.z), 1.0);
        var inside = 1.0;
        if (most > 1.0) { inside = min(inside, (1.0 - to) / max(most - to, 1e-6)); }
        if (least < 0.0) { inside = min(inside, to / max(to - least, 1e-6)); }
        return to + (out - to) * max(inside, 0.0);
    }
    let v = through(DISPLAY_TO, c);
    if (how == 3u) {
        return through(DISPLAY_BACK, vec3f(sigmoid(v.x), sigmoid(v.y), sigmoid(v.z)));
    }
    let a = 0.6 * max(v, vec3f(0.0));
    let curve = (a * (2.51 * a + 0.03)) / (a * (2.43 * a + 0.59) + 0.14);
    return through(DISPLAY_BACK, min(curve, vec3f(1.0)));
}

// Light of `x` times `lift` that rolls off to white. As 1 less what is left to it.
fn exposed(x: f32, lift: f32) -> f32 {
    let y = x * lift;
    if (lift <= 1.0 || y <= KNEE) { return y; }
    let start = KNEE / lift;
    let z = (x - start) / (1.0 - start);
    let m = (lift - KNEE) / (1.0 - KNEE);
    return 1.0 - (1.0 - KNEE) * (1.0 - z) / (1.0 + (m - 1.0) * z);
}
fn toned(own: vec3f) -> vec3f {
    let at = whole(TONE_CURVE_AT);
    if (at == 0u) { return own; }
    let c = clamp(own, vec3f(0.0), vec3f(1.0));
    let last = n[TONE_CURVE_LAST];
    let hi = max(max(c.x, c.y), c.z);
    let lo = min(min(c.x, c.y), c.z);
    let high = between(at, last, hi * last);
    let low = between(at, last, lo * last);
    if (hi <= lo) { return vec3f(low); }
    return low + (high - low) * (c - lo) / (hi - lo);
}

fn curved(own: vec3f) -> vec3f {
    if (n[CURVED] == 0.0) { return own; }
    var out = own;
    let last = n[CURVE_LAST];
    for (var c = 0u; c < 3u; c++) {
        var v = encode(clamp(out[c], 0.0, 1.0));
        for (var k = 0u; k < whole(CURVES); k++) {
            v = between(whole(CURVES_AT) + k * (u32(last) + 1u), last, v * last);
        }
        let at = whole(CHANNELS_AT + c);
        if (at > 0u) { v = between(at, last, v * last); }
        // What is brighter than white stays as much brighter as it was.
        out[c] = decode(v) * select(1.0, max(out[c], 1.0), whole(DISPLAY) == 5u);
    }
    return out;
}

const HUES = array<f32, 8>(29.0, 58.0, 105.0, 142.0, 195.0, 258.0, 300.0, 340.0);

fn mixed(own: vec3f, saturation: f32) -> vec3f {
    let start = lab(own);
    var l = start.x;
    let seen = hue(start);
    var turn = seen.x;
    var chroma = seen.y;
    if (n[MIXES] > 0.0) {
        var hues = HUES;
        var k = 7u;
        for (var i = 0u; i < 8u; i++) { if (hues[i] <= turn) { k = i; } }
        let next = (k + 1u) % 8u;
        let part = smooth3(turned(turn - hues[k]) / turned(hues[next] - hues[k]));
        let by = mix(three(MIXER + 3u * k), three(MIXER + 3u * next), part);
        let sure = smooth3(chroma / 0.03);
        turn += 45.0 * by.x * sure;
        chroma *= 1.0 + by.y * sure;
        l *= 1.0 + 0.5 * by.z * sure * smooth3(chroma / 0.12);
    }
    let vibrance = n[VIBRANCE];
    if (vibrance != 0.0) {
        let dull = 1.0 - smooth3(chroma / 0.25);
        let skin = 1.0 - 0.6 * smooth3(1.0 - abs(turned(turn) - 50.0) / 35.0);
        chroma *= 1.0 + vibrance * dull * select(1.0, skin, vibrance > 0.0);
    }
    chroma *= max(1.0 + n[SATURATION], 0.0) * max(1.0 + saturation, 0.0);
    var c = vec3f(l, chroma * cos(radians(turn)), chroma * sin(radians(turn)));
    if (n[GRADES] > 0.0) {
        let at = clamp(l, 0.0, 1.0);
        let middle = 0.57 + 0.3 * n[BALANCE];
        let dark = 1.0 - smooth3(at / middle);
        let bright = smooth3((at - middle) / (1.0 - middle));
        let parts = vec4f(dark, 1.0 - dark - bright, bright, 1.0)
            * smooth3(at * 8.0) * smooth3((1.0 - at) * 8.0);
        for (var k = 0u; k < 4u; k++) {
            let tint = three(GRADING + 3u * k);
            let angle = radians(tint.x);
            c += parts[k] * vec3f(0.15 * tint.z, 0.12 * tint.y * cos(angle), 0.12 * tint.y * sin(angle));
        }
    }
    return from_lab(c);
}

fn pixel(p: vec3f, i: u32) -> vec3f {
    let at = 5u * i;
    let placed = n[PLACED] > 0.0;
    let guided = n[GUIDED] > 0.0;
    var near = Around();
    var gain = 1.0;
    if (placed) {
        gain = places[at + 2u];
        if (guided) { near = surroundings(vec2f(places[at], places[at + 1u])); }
    }
    let ratio = three(RATIO);
    var q = unclipped(p * ratio, near.colour) * gain;
    let lift = n[LIFT];
    let locals = whole(LOCALS);
    var presence = three(PRESENCE);
    var up = 0.0;
    var saturation = 0.0;
    let seen = log2(max(dot(vec3f(0.25, 0.5, 0.25), p), exp2(-14.0)));
    var luminance = 0.0;
    var own_hue = vec2f(0.0);
    if (n[RANGED] > 0.0) {
        let c = through(TO_PROPHOTO, q * lift);
        luminance = encode(clamp(lit(c), 0.0, 1.0));
        own_hue = hue(lab(through(TO_SRGB, c)));
    }
    for (var k = 0u; k < locals; k++) {
        let l = whole(LOCALS_AT) + k * LOCAL;
        let by = weight(l, i, luminance, own_hue);
        if (by <= 0.0) { continue; }
        q *= 1.0 + by * (three(l) - 1.0);
        up += by * n[l + 3u];
        saturation += by * n[l + 4u];
        presence += by * three(l + 5u);
    }
    let dehaze = presence.z;
    if (dehaze != 0.0 && guided) {
        let air = three(AIR) * ratio;
        let clear = clamp(near.clear.x * seen + near.clear.y, 0.0, 1.0);
        var left = 1.0 + 0.6 * max(dehaze, -1.0);
        if (dehaze > 0.0) { left = 1.0 / max(1.0 - 0.9 * min(dehaze, 1.0) * (1.0 - clear), 0.2); }
        q = (q - air) * left + air;
    }
    if (guided || n[TONED] > 0.0 || locals > 0u) {
        let shift = log2(max(dot(three(LUMA), q), 1e-6)) - seen;
        var fine = seen;
        var coarse = seen;
        if (guided) {
            fine = near.fine.x * seen + near.fine.y;
            coarse = near.coarse.x * seen + near.coarse.y;
        }
        up += 0.8 * presence.x * (seen - fine) + 0.8 * presence.y * (fine - coarse);
        let by = shift + n[RAISE] + up;
        let own = seen + by;
        let surround = coarse + by;
        if (n[TONED] > 0.0) { up += raised_by(whole(TONE_AT), own, surround); }
        for (var k = 0u; k < locals; k++) {
            let l = whole(LOCALS_AT) + k * LOCAL;
            if (n[l + 18u] == 0.0) { continue; }
            // Again: a pixel has no room for as many as there may be.
            let part = weight(l, i, luminance, own_hue);
            if (part > 0.0) { up += part * raised_by(whole(l + 19u), own, surround); }
        }
    }
    let creative = exp2(up);
    let how = whole(DISPLAY);
    var out: vec3f;
    if (how == 0u) {
        let most = n[MOST];
        let top = most * lift;
        let v = q * creative / most;
        out = profiled(vec3f(exposed(v.x, top), exposed(v.y, top), exposed(v.z, top)));
        out = toned(mapped(LOOK, out));
    } else if (how == 1u) {
        out = profiled(q * lift * creative);
    } else if (how == 5u) {
        out = for_hdr(mapped(LOOK, profiled(q * lift * creative)));
    } else {
        out = displayed(profiled(q * lift * creative * n[MIDDLE]), how);
    }
    out = curved(out);
    if (n[MIXES] > 0.0 || n[GRADES] > 0.0 || n[SATURATION] != 0.0 || n[VIBRANCE] != 0.0 || saturation != 0.0) {
        out = through(FROM_SRGB, mixed(through(TO_SRGB, out), saturation));
    }
    return through(OUT, out);
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3u) {
    let width = whole(WIDTH);
    if (id.x >= width || id.y >= whole(HEIGHT)) { return; }
    let i = id.y * width + id.x;
    let p = vec3f(light[3u * i], light[3u * i + 1u], light[3u * i + 2u]);
    let done = pixel(p, i);
    if (n[LINEAR] > 0.0) {
        made[3u * i] = bitcast<u32>(done.x);
        made[3u * i + 1u] = bitcast<u32>(done.y);
        made[3u * i + 2u] = bitcast<u32>(done.z);
        return;
    }
    let v = vec3u(clamp(done, vec3f(0.0), vec3f(1.0)) * 65535.0 + 0.5);
    let at = whole(LEVELS_AT);
    let c = vec3u(vec3f(n[at + v.x], n[at + v.y], n[at + v.z]));
    made[i] = c.x | (c.y << 8u) | (c.z << 16u) | (255u << 24u);
}
