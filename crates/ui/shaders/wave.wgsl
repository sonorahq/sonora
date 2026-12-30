// The visualizer's wave: the Catmull-Rom spline through the levels of one channel, drawn as a
// stroke along it and, where `FILLED`, a body under it that fades towards the floor. One instance
// draws up to six spans of the spline and shades only their own columns of pixels, so
// neighbouring instances never blend over each other.
//
// The file is compiled behind a header that sets `HALF_WIDTH`, half the stroke's width, `BLUR`, the
// standard deviation of the blur its edges carry, `EDGE`, how far past the stroke that blur still
// shows, all in logical pixels, and `FILLED`.
//
// params[0..2]  the heights of eleven consecutive points in logical pixels from the top of the
//               instance. The spans drawn run from the third to the ninth, and the points around
//               them bend and reach into those. A height repeated past an end of the wave stands
//               for a missing point.
// params[2].w   the radius of the wave's bottom corners. An instance that reaches into one ends at
//               the wave's floor
// params[3]     the number of the first of those points, how far right of the wave's left edge the
//               instance starts, how far apart the points are, and the width of the wave
// colors[0]     the stroke's colour
// colors[1]     the body's colour at the top of the wave
// colors[2]     the body's colour at the floor

/// How many straight pieces stand in for a span of the spline when the distance to it is measured.
const PIECES: u32 = 16u;

/// A point of the wave. Every point stands in the middle of its band but the first and the last,
/// which stand at the sides of the wave.
fn point_at(input: ShaderInput, slot: u32) -> vec2<f32> {
    let place = input.params[3];
    let across = clamp((place.x + f32(slot) - 0.5) * place.z, 0.0, place.w) - place.y;
    return vec2<f32>(across, input.params[slot / 4u][slot % 4u]);
}

/// The point at `t` along the cubic from `a` to `d` with control points `b` and `c`.
fn cubic_at(a: vec2<f32>, b: vec2<f32>, c: vec2<f32>, d: vec2<f32>, t: f32) -> vec2<f32> {
    let u = 1.0 - t;
    return a * (u * u * u) + b * (3.0 * u * u * t) + c * (3.0 * u * t * t) + d * (t * t * t);
}

/// The distance from `p` to the span that starts at the point in `slot`.
fn span_distance(input: ShaderInput, slot: u32) -> f32 {
    let p = input.position;
    let previous = point_at(input, slot - 1u);
    let head = point_at(input, slot);
    let tail = point_at(input, slot + 1u);
    let following = point_at(input, slot + 2u);
    // A span that starts and ends at one place is a missing one past an end of the wave.
    if head.x == tail.x {
        return 1e9;
    }
    // The ends of the wave are cut square, so nothing past them along the line counts.
    let starts = previous.x == head.x;
    let ends = following.x == tail.x;
    let first = head + (tail - previous) / 6.0;
    let second = tail - (following - head) / 6.0;
    var nearest = 1e9;
    var start = head;
    for (var piece = 1u; piece <= PIECES; piece++) {
        let end = cubic_at(head, first, second, tail, f32(piece) / f32(PIECES));
        let along = end - start;
        let t = dot(p - start, along) / max(dot(along, along), 1e-9);
        if !((starts && piece == 1u && t < 0.0) || (ends && piece == PIECES && t > 1.0)) {
            nearest = min(nearest, distance(p, start + along * saturate(t)));
        }
        start = end;
    }
    return nearest;
}

/// How high the wave stands at `x`, inside the span that starts at the point in `slot`.
fn height_at(input: ShaderInput, slot: u32, x: f32) -> f32 {
    let previous = point_at(input, slot - 1u);
    let head = point_at(input, slot);
    let tail = point_at(input, slot + 1u);
    let following = point_at(input, slot + 2u);
    let first = head + (tail - previous) / 6.0;
    let second = tail - (following - head) / 6.0;
    // Evenly spaced points make `x` run evenly along the span. Next to the ends of the wave it does
    // not, which two steps of Newton's method make up for.
    var t = saturate((x - head.x) / max(tail.x - head.x, 1e-6));
    for (var step = 0u; step < 2u; step++) {
        let u = 1.0 - t;
        let slope = 3.0 * (u * u * (first.x - head.x) + 2.0 * u * t * (second.x - first.x)
            + t * t * (tail.x - second.x));
        t = saturate(t - (cubic_at(head, first, second, tail, t).x - x) / max(slope, 1e-6));
    }
    return cubic_at(head, first, second, tail, t).y;
}

/// The share of a blurred half plane that shows `inside` logical pixels in from its edge.
fn soft_edge(inside: f32, scale_factor: f32) -> f32 {
    if BLUR <= 0.0 {
        return saturate(inside * scale_factor + 0.5);
    }
    let x = abs(inside) / (BLUR * 1.41421356);
    let q = 1.0 + x * (0.278393 + x * (0.230389 + x * (0.000972 + x * 0.078108)));
    let error = 1.0 - 1.0 / (q * q * q * q);
    return 0.5 + 0.5 * select(-error, error, inside >= 0.0);
}

/// How much of the pixel at `p` the rounded bottom corners of the wave leave.
fn rounding(input: ShaderInput, p: vec2<f32>) -> f32 {
    let radius = input.params[2].w;
    let place = input.params[3];
    let across = p.x + place.y;
    let past = vec2<f32>(
        radius - min(across, place.w - across),
        p.y - (input.size.y - radius),
    );
    if past.x <= 0.0 || past.y <= 0.0 {
        return 1.0;
    }
    return saturate((radius - length(past)) * input.scale_factor + 0.5);
}

fn shade(input: ShaderInput) -> vec4<f32> {
    let p = input.position;
    let place = input.params[3];
    let band = floor((p.x + place.y) / place.z + 0.5);
    let slot = u32(clamp(band - place.x, 2.0, 7.0));

    // The control points of these spans stand no further out than this, so away from it the line
    // is out of reach.
    var high = 1e9;
    var low = -1e9;
    for (var around = slot - 1u; around <= slot + 2u; around++) {
        let bend = abs(point_at(input, around + 1u).y - point_at(input, around - 1u).y) / 6.0;
        let level = point_at(input, around).y;
        high = min(high, level - bend);
        low = max(low, level + bend);
    }
    let reach = HALF_WIDTH + EDGE;
    var nearest = 1e9;
    if p.y > high - reach && p.y < low + reach {
        nearest = min(
            span_distance(input, slot),
            min(span_distance(input, slot - 1u), span_distance(input, slot + 1u)),
        );
    }
    let scale = input.scale_factor;
    var stroke = soft_edge(HALF_WIDTH - nearest, scale);
    if BLUR > 0.0 {
        // The blur takes from the line on both of its sides.
        stroke -= soft_edge(-HALF_WIDTH - nearest, scale);
    }
    let line = input.colors[0].a * stroke;
    let left = rounding(input, p);
    if !FILLED {
        return vec4<f32>(input.colors[0].rgb, line * left);
    }

    let fade = saturate((p.y - reach) / max(input.size.y - reach, 1e-6));
    let under = select(-nearest, nearest, p.y > height_at(input, slot, p.x));
    let body = mix(input.colors[1].a, input.colors[2].a, fade) * soft_edge(under, scale);
    return vec4<f32>(input.colors[0].rgb, (line + body * (1.0 - line)) * left);
}
