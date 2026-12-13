// The line of the visualizer's glow: a stroke along the Catmull-Rom spline through the wave's
// points, drawn as one column of the wave per instance. Each instance shades only the pixels of
// its own column, so neighbouring columns never blend over each other, and it measures the
// distance to the span its column holds and to the spans on either side, which reach into it.
// Coverage follows that distance rather than the way GPUI covers a path, a difference the glow's
// blur hides.
//
// params[0..2]  six consecutive points of the wave, two to a vector, in logical pixels from the
//               top left of the instance: the span of this column runs from the third to the
//               fourth. A point repeated at either end of the wave stands for a missing one.
// params[3].x   half the stroke's width in logical pixels
// colors[0]     the stroke's colour

/// How many straight pieces stand in for a span of the spline. The glow's blur hides what that
/// takes off its curves.
const PIECES: u32 = 16u;

/// The point at `t` along the cubic from `a` to `d` with control points `b` and `c`.
fn cubic_at(a: vec2<f32>, b: vec2<f32>, c: vec2<f32>, d: vec2<f32>, t: f32) -> vec2<f32> {
    let u = 1.0 - t;
    return a * (u * u * u) + b * (3.0 * u * u * t) + c * (3.0 * u * t * t) + d * (t * t * t);
}

/// The distance from `p` to the span from `head` to `tail` of the spline whose neighbouring
/// points are `previous` and `following`, flattened into `PIECES` straight pieces.
fn span_distance(p: vec2<f32>, previous: vec2<f32>, head: vec2<f32>, tail: vec2<f32>,
    following: vec2<f32>) -> f32 {
    // A span that starts and ends at one point is the missing one past an end of the wave.
    if all(head == tail) {
        return 1e9;
    }
    // The wave's own ends are cut square, so nothing past them along the line counts.
    let starts = all(previous == head);
    let ends = all(following == tail);
    let first = head + (tail - previous) / 6.0;
    let second = tail - (following - head) / 6.0;
    var nearest = 1e9;
    var start = head;
    for (var piece = 1u; piece <= PIECES; piece++) {
        let end = cubic_at(head, first, second, tail, f32(piece) / f32(PIECES));
        let along = end - start;
        let length_squared = dot(along, along);
        var t = 0.0;
        if length_squared > 0.0 {
            t = dot(p - start, along) / length_squared;
        }
        if (starts && piece == 1u && t < 0.0) || (ends && piece == PIECES && t > 1.0) {
            start = end;
            continue;
        }
        t = clamp(t, 0.0, 1.0);
        nearest = min(nearest, distance(p, start + along * t));
        start = end;
    }
    return nearest;
}

fn shade(input: ShaderInput) -> vec4<f32> {
    let p0 = input.params[0].xy;
    let p1 = input.params[0].zw;
    let p2 = input.params[1].xy;
    let p3 = input.params[1].zw;
    let p4 = input.params[2].xy;
    let p5 = input.params[2].zw;
    let half_width = input.params[3].x;

    let p = input.position;
    let nearest = min(
        span_distance(p, p1, p2, p3, p4),
        min(
            span_distance(p, p0, p1, p2, p3),
            span_distance(p, p2, p3, p4, p5),
        ),
    );
    let covered = saturate((half_width - nearest) * input.scale_factor + 0.5);
    let color = input.colors[0];
    return vec4<f32>(color.rgb, color.a * covered);
}
