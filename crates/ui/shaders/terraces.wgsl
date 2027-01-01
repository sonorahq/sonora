// Terraces: a plateau, and a surface in wide, soft steps that falls away around it, the way contour
// lines open out around a hill. The first step hugs the plateau and each one after it is about twice
// as wide. A low light falls across them, and three related colours melt into each other. The
// plateau itself is even, since words lie there.
//
// params[0].x  the angle the light falls from, radians in a y-down frame
// params[0].y  1 on a dark ground, 0 on a light one
// params[0].z  the corner radius of the plateau, logical pixels
// params[1]    the plateau as left, top, width and height
// colors[0]    the ground
// colors[1..3] the colours from the deepest to the brightest

// How wide the first step is.
const FIRST: f32 = 58.0;
// How far from the plateau the colours stand in full.
const FALL: f32 = 460.0;

// How far `p` lies from the plateau.
fn off(p: vec2<f32>, input: ShaderInput) -> f32 {
    let place = input.params[1];
    let half = place.zw * 0.5;
    let r = min(input.params[0].z, min(half.x, half.y));
    let q = abs(p - place.xy - half) - half + r;
    return length(max(q, vec2<f32>(0.0))) + min(max(q.x, q.y), 0.0) - r;
}

// Which step `p` lies on, and how far across it. Far from the plateau the steps wander, so they
// read as ground and never as a frame.
fn climb(p: vec2<f32>, input: ShaderInput) -> f32 {
    let d = off(p, input);
    let far = smoothstep(10.0, 380.0, d);
    let wander = gradient_noise(p * 0.0019 + vec2<f32>(3.7, 1.9)) * 300.0
        + gradient_noise(p * 0.0046 + vec2<f32>(9.1, 5.3)) * 36.0;
    return log2(1.0 + max(d + wander * far, 0.0) / FIRST) * 1.35;
}

// The light of the three colours at `p`, before the relief.
fn pools(p: vec2<f32>, input: ShaderInput) -> vec3<f32> {
    let u = p / input.size - 0.5;
    let angle = input.params[0].x + sin(input.time * 0.07) * 0.08;
    let toward = vec2<f32>(cos(angle), sin(angle));
    let near = u - toward * vec2<f32>(0.66, 0.62);
    let far = u - rotate(toward, 1.7) * vec2<f32>(0.5, 0.5);
    let bright = exp(-dot(near, near) * 3.4);
    let mid = exp(-dot(far, far) * 3.0);
    let deep = srgb_to_linear(input.colors[1].rgb);
    let middle = srgb_to_linear(input.colors[2].rgb);
    let high = srgb_to_linear(input.colors[3].rgb);
    let color = mix(deep, middle, saturate(mid * 0.7 + bright));
    return mix(color, high, saturate(bright * bright));
}

fn shade(input: ShaderInput) -> vec4<f32> {
    let p = input.position;
    let dark = input.params[0].y;
    let ground = srgb_to_linear(input.colors[0].rgb);
    let base = srgb_to_linear(input.colors[1].rgb);

    let d = off(p, input);
    let run = climb(p, input);
    let slope = vec2<f32>(climb(p + vec2<f32>(1.0, 0.0), input) - run,
        climb(p + vec2<f32>(0.0, 1.0), input) - run);
    let steep = max(length(slope), 0.00001);
    let out = slope / steep;
    let across = fract(run);
    let toward = vec2<f32>(cos(input.params[0].x), sin(input.params[0].x));
    let side = 0.5 - 0.5 * dot(out, toward);

    // A step darkens slowly towards the next one, whose edge is a few pixels soft.
    let edge = clamp(5.0 * steep, 0.02, 0.5);
    let fold = smoothstep(0.1, 1.0, across / (1.0 - edge)) * (1.0 - smoothstep(1.0 - edge, 1.0, across));

    // Its upper edge catches a little of the light where it faces it.
    let lip = exp(-pow(across / 0.2, 2.0)) * side;

    let come = smoothstep(0.0, FALL, d);
    let outside = smoothstep(-0.75, 0.75, d * input.scale_factor);
    let light = pools(p, input);
    var color: vec3<f32>;
    if (dark > 0.5) {
        let even = ground + base * 0.22;
        let lit = ground + mix(base * 0.62, light, come)  * (1.0 + 0.16 * lip - fold * mix(0.46, 0.3, side));
        color = mix(even, lit, outside);
    } else {
        let even = ground;
        let lit = mix(ground, light, mix(0.5, 1.0, come))  * (1.0 + 0.03 * lip - fold * mix(0.17, 0.1, side));
        color = mix(even, lit, outside);
    }
    return vec4<f32>(dither(linear_to_srgb(saturate(color)), input.frag_coord), 1.0);
}
