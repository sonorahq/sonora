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
const PIECES: f32 = 16.0;

/// How far from the middle of the line it still shows.
const REACH: f32 = HALF_WIDTH + EDGE;

/// One span of the spline, a cubic that starts at `head` and ends at `tail`.
struct Span {
    head: vec2<f32>,
    first: vec2<f32>,
    second: vec2<f32>,
    tail: vec2<f32>,
    /// Whether the wave starts or ends with this span.
    starts: bool,
    ends: bool,
    /// Whether `x` runs evenly along the span, as it does wherever the points around it are evenly
    /// spaced.
    even: bool,
}

/// The span from `head` to `tail`, bent by the points on either side of it.
fn span_between(previous: vec2<f32>, head: vec2<f32>, tail: vec2<f32>, following: vec2<f32>) -> Span {
    let step = tail.x - head.x;
    let slack = step * 0.001;
    return Span(
        head,
        head + (tail - previous) / 6.0,
        tail - (following - head) / 6.0,
        tail,
        previous.x == head.x,
        following.x == tail.x,
        abs(head.x - previous.x - step) < slack && abs(following.x - tail.x - step) < slack,
    );
}

/// The point at `t` along `span`.
fn along_span(span: Span, t: f32) -> vec2<f32> {
    let u = 1.0 - t;
    return span.head * (u * u * u) + span.first * (3.0 * u * u * t)
        + span.second * (3.0 * u * t * t) + span.tail * (t * t * t);
}

/// The six points around the span that starts at the point in `slot`, which are its own ends and
/// two points on either side. Every point stands in the middle of its band but the first and the
/// last, which stand at the sides of the wave.
fn points_around(input: ShaderInput, slot: u32) -> array<vec2<f32>, 6> {
    // The heights are shifted into place. Reading them by an index the compiler cannot know makes
    // a GPU keep all of them in memory for every pixel.
    let skipped = slot - 2u;
    var near = input.params[0];
    var far = input.params[1];
    let last = input.params[2];
    if (skipped & 4u) != 0u {
        near = far;
        far = last;
    }
    if (skipped & 2u) != 0u {
        near = vec4<f32>(near.zw, far.xy);
        far = vec4<f32>(far.zw, last.xy);
    }
    if (skipped & 1u) != 0u {
        near = vec4<f32>(near.yzw, far.x);
        far = vec4<f32>(far.yzw, 0.0);
    }

    let place = input.params[3];
    let first = place.x + f32(skipped) - 0.5;
    let side = vec4<f32>(place.w);
    let left = clamp((vec4<f32>(0.0, 1.0, 2.0, 3.0) + first) * place.z, vec4<f32>(0.0), side) - place.y;
    let right = clamp((vec2<f32>(4.0, 5.0) + first) * place.z, vec2<f32>(0.0), side.xy) - place.y;
    return array<vec2<f32>, 6>(
        vec2<f32>(left.x, near.x),
        vec2<f32>(left.y, near.y),
        vec2<f32>(left.z, near.z),
        vec2<f32>(left.w, near.w),
        vec2<f32>(right.x, far.x),
        vec2<f32>(right.y, far.y),
    );
}

/// The distance from `p` to `span`, or anything past `REACH` where it is further than that.
fn span_distance(p: vec2<f32>, span: Span) -> f32 {
    let across = span.tail.x - span.head.x;
    // A span that starts and ends at one place is a missing one past an end of the wave.
    if across == 0.0 {
        return 1e9;
    }
    // Only the pieces less than `REACH` to the left or the right can come that close.
    var piece = 0.0;
    var end = PIECES;
    if span.even {
        let middle = p.x - span.head.x;
        piece = floor(clamp((middle - REACH) / across * PIECES, 0.0, PIECES - 1.0));
        end = ceil(clamp((middle + REACH) / across * PIECES, 1.0, PIECES));
    }
    var nearest = 1e18;
    var start = along_span(span, piece / PIECES);
    for (; piece < end; piece += 1.0) {
        let stop = along_span(span, (piece + 1.0) / PIECES);
        let along = stop - start;
        let t = dot(p - start, along) / max(dot(along, along), 1e-9);
        // The ends of the wave are cut square, so nothing past them along the line counts.
        let past = (span.starts && piece == 0.0 && t < 0.0)
            || (span.ends && piece == PIECES - 1.0 && t > 1.0);
        let away = p - start - along * saturate(t);
        nearest = min(nearest, select(dot(away, away), 1e18, past));
        start = stop;
    }
    return sqrt(nearest);
}

/// How high the wave stands at `x`, inside `span`.
fn height_at(span: Span, x: f32) -> f32 {
    var t = saturate((x - span.head.x) / max(span.tail.x - span.head.x, 1e-6));
    if !span.even {
        // Two steps of Newton's method make up for `x` not running evenly.
        for (var step = 0u; step < 2u; step++) {
            let u = 1.0 - t;
            let slope = 3.0 * (u * u * (span.first.x - span.head.x)
                + 2.0 * u * t * (span.second.x - span.first.x)
                + t * t * (span.tail.x - span.second.x));
            t = saturate(t - (along_span(span, t).x - x) / max(slope, 1e-6));
        }
    }
    return along_span(span, t).y;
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
    let points = points_around(input, slot);

    // The control points of the spans that can reach the pixel stand no further out than this.
    let levels = vec4<f32>(points[1].y, points[2].y, points[3].y, points[4].y);
    let before = vec4<f32>(points[0].y, levels.xyz);
    let after = vec4<f32>(levels.yzw, points[5].y);
    let bends = abs(after - before) / 6.0;
    let highest = levels - bends;
    let lowest = levels + bends;
    let high = min(min(highest.x, highest.y), min(highest.z, highest.w)) - REACH;
    let low = max(max(lowest.x, lowest.y), max(lowest.z, lowest.w)) + REACH;
    let rgb = input.colors[0].rgb;
    if p.y <= high || (!FILLED && p.y >= low) {
        return vec4<f32>(rgb, 0.0);
    }

    let scale = input.scale_factor;
    var line = 0.0;
    var under = 1.0;
    if p.y < low {
        let own = span_between(points[1], points[2], points[3], points[4]);
        var nearest = span_distance(p, own);
        if p.x - own.head.x < REACH {
            let left = span_between(points[0], points[1], points[2], points[3]);
            nearest = min(nearest, span_distance(p, left));
        }
        if own.tail.x - p.x < REACH {
            let right = span_between(points[2], points[3], points[4], points[5]);
            nearest = min(nearest, span_distance(p, right));
        }
        line = soft_edge(HALF_WIDTH - nearest, scale);
        if BLUR > 0.0 {
            // The blur takes from the line on both of its sides.
            line -= soft_edge(-HALF_WIDTH - nearest, scale);
        }
        line *= input.colors[0].a;
        if FILLED {
            under = soft_edge(select(-nearest, nearest, p.y > height_at(own, p.x)), scale);
        }
    }
    let left = rounding(input, p);
    if !FILLED {
        return vec4<f32>(rgb, line * left);
    }

    let fade = saturate((p.y - REACH) / max(input.size.y - REACH, 1e-6));
    let body = mix(input.colors[1].a, input.colors[2].a, fade) * under;
    return vec4<f32>(rgb, (line + body * (1.0 - line)) * left);
}
