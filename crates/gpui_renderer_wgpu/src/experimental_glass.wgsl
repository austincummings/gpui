struct GlassParams {
    center: vec2f,
    half_size: vec2f,
    radii: vec4f, // Clockwise from top left.
    clip_min: vec2f,
    clip_max: vec2f,
    scale_factor: f32,
    opacity: f32,
    depth: f32,
    frost: f32,
    refraction: f32,
    dispersion: f32,
    specular: f32,
    rim: f32,
    tint: vec4f,
    contact: vec2f,
    light_direction: vec2f,
    highlight: f32,
    pressure: f32,
    highlight_radius: f32,
    debug_mode: u32,
    companions: array<vec4f, 3>, // center.xy, half_size.xy; zero width ends the list
    companion_radii: vec3f,
    fusion_distance: f32,
    companion_optics: array<vec4f, 3>, // depth, frost, refraction, specular
    companion_contacts: array<vec4f, 3>, // pointer.xy, highlight, pressure
}

@group(0) @binding(0) var<uniform> glass: GlassParams;
@group(1) @binding(0) var backdrop: texture_2d<f32>;
@group(1) @binding(1) var linear_sampler: sampler;

@vertex
fn vs_glass(@builtin(vertex_index) index: u32) -> @builtin(position) vec4f {
    let triangle = array(vec2f(-1, -1), vec2f(3, -1), vec2f(-1, 3));
    return vec4f(triangle[index], 0, 1);
}

@fragment
fn fs_transfer(@builtin(position) position: vec4f) -> @location(0) vec4f {
    return textureLoad(backdrop, vec2i(position.xy), 0);
}

fn sample_at(pixel: vec2f) -> vec4f {
    return textureSampleLevel(backdrop, linear_sampler, pixel / vec2f(textureDimensions(backdrop)), 0);
}

// Filter premultiplied color and coverage together: a displaced stroke has
// to vacate its old alpha as well as carry coverage to its new position.
fn frosted(pixel: vec2f, frost: f32) -> vec4f {
    if (frost == 0) {
        return sample_at(pixel);
    }
    var fine = vec4f(0);
    if (frost < 2.5) {
        // Preserve the light five-tap diffusion of clear glass at 0.7 px.
        let a = vec2f(0.72, 0.25) * (frost / 0.7);
        let b = vec2f(-a.y, a.x);
        fine = 0.4 * sample_at(pixel) + 0.15 * (
            sample_at(pixel + a) + sample_at(pixel - a) +
            sample_at(pixel + b) + sample_at(pixel - b));
        if (frost <= 1.5) {
            return fine;
        }
    }

    // Approximate a separable tent with a fixed budget, not five widely
    // spaced copies of sharp detail. The coprime stride visits each stratum
    // on both axes once. Inverse tent CDF concentrates taps in the center.
    var sum = vec4f(0);
    for (var i = 0; i < 64; i++) {
        let u = (f32(i) + 0.5) / 64;
        let q = 2 * fract(vec2f(1, 25) * u) - 1;
        let offset = sign(q) * (1 - sqrt(1 - abs(q)));
        sum += sample_at(pixel + offset * (1.25 * frost));
    }
    return mix(fine, sum / 64, smoothstep(1.5, 2.5, frost));
}

fn transmitted(pixel: vec2f, displacement: vec2f, frost: f32) -> vec4f {
    let source = pixel + displacement;
    let color = frosted(source, frost);
    if (glass.dispersion == 0 || all(displacement == vec2f(0))) {
        return color;
    }
    // Shorter wavelengths bend more. Only split color where both samples
    // have coverage, retaining the central ray's alpha. This reduces to
    // independent RGB samples on opaque paint and never divides by alpha.
    let split = displacement * (0.2 * glass.dispersion);
    let red = frosted(source - split, frost);
    let blue = frosted(source + split, frost);
    let rb = color.rb * (1 - vec2f(red.a, blue.a)) + vec2f(red.r, blue.b) * color.a;
    return vec4f(rb.x, color.g, rb.y, color.a);
}

struct Surface {
    inset: f32,
    direction: vec2f,
    crown: vec2f,
    optics: vec4f,
    glint: vec2f,
}

// Compute the falloff at each contact *before* blending. Averaging pointer
// positions would create a third highlight between two active controls.
fn glint_at(pixel: vec2f, contact: vec4f, radius: f32) -> vec2f {
    if (contact.z == 0) { return vec2f(0); }
    let falloff = 1 - smoothstep(0., radius, length(pixel - contact.xy));
    return contact.z * falloff * vec2f(1, contact.w * falloff);
}

fn rounded(p: vec2f, half_size: vec2f, radius: f32, optics: vec4f, glint: vec2f) -> Surface {
    let depth = optics.x;
    let edge = abs(p) - half_size;
    let q = edge + radius;
    let inset = radius - length(max(q, vec2f(0))) - min(max(q.x, q.y), 0);
    // Keep the normal continuous even where the bevel is wider than a corner.
    let outward = sign(p) * max(edge + max(radius, depth), vec2f(0));
    let direction = outward / max(length(outward), 0.001);
    let zoom = min(0.045, (depth / 3) / max(half_size.x, half_size.y));
    return Surface(inset, direction, clamp(p, -half_size, half_size) * zoom, optics, glint);
}

fn compound(pixel: vec2f, first: Surface) -> Surface {
    // Compact quadratic fields. The isosurface is length(weights) == r.
    // At a gap of r the facing contours have no mutual influence. The neck
    // closes at sqrt(2)*(r - gap/2) == r. Unlike successive smooth minima
    // this is symmetric for three or four members.
    let r = glass.fusion_distance;
    var nearest = first;
    let w = max(r + first.inset, 0);
    var sum = w;
    var squares = w * w;
    var gradient = first.direction * w;
    var crown = first.crown * w;
    var optics = first.optics * w;
    var glint = first.glint * w;
    for (var i = 0u; i < 3u; i++) {
        let box = glass.companions[i];
        if (box.z == 0) { break; }
        let radius = clamp(min(box.z, box.w) * 1.7, 40 * glass.scale_factor, 112 * glass.scale_factor);
        let member = rounded(pixel - box.xy, box.zw, glass.companion_radii[i],
            glass.companion_optics[i], glint_at(pixel, glass.companion_contacts[i], radius));
        if (member.inset > nearest.inset) { nearest = member; }
        let weight = max(r + member.inset, 0);
        squares += weight * weight;
        sum += weight;
        gradient += member.direction * weight;
        crown += member.crown * weight;
        optics += member.optics * weight;
        glint += member.glint * weight;
    }
    // Even at zero attraction, blend the optics in an overlap rather than
    // switching abruptly between the two magnification centers.
    if (sum == 0) { return nearest; }
    // Derivative of length(weights). Limit its length without normalizing
    // away cancellation: opposing bevels meet at a flat saddle, not a flip.
    let magnitude = sqrt(squares);
    let direction = gradient / max(max(length(gradient), magnitude), 0.00001);
    return Surface(magnitude - r, direction, crown / sum, optics / sum, glint / sum);
}

@fragment
fn fs_glass(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let pixel = position.xy;
    let original = textureLoad(backdrop, vec2i(pixel), 0);
    if (any(pixel < glass.clip_min) || any(pixel >= glass.clip_max) || glass.opacity == 0) {
        return original;
    }

    let p = pixel - glass.center;
    let pair = select(glass.radii.xy, glass.radii.wz, p.y >= 0);
    let radius = select(pair.x, pair.y, p.x >= 0);
    let grouped = glass.companions[0].z > 0;
    let optics = vec4f(glass.depth, glass.frost, glass.refraction, glass.specular);
    let contact = vec4f(glass.contact, glass.highlight, glass.pressure);
    var surface = rounded(p, glass.half_size, radius, optics, glint_at(pixel, contact, glass.highlight_radius));
    if (grouped) {
        surface = compound(pixel, surface);
    }
    let inset = surface.inset;
    let coverage = saturate(inset + 0.5);
    if (coverage == 0) { return original; }
    // Round the surface away from the flat face along a quarter circle.
    let scale = glass.scale_factor;
    let direction = surface.direction;
    let strength = select(1., min(1., length(direction)), grouped);
    let depth = surface.optics.x;
    let bevel = saturate(1 - inset / max(depth, 0.001));
    let tilt = bevel * strength;
    let normal = vec3f(direction * bevel, sqrt(max(1 - tilt * tilt, 0)));
    let ray = refract(vec3f(0, 0, -1), normal, 1.0 / 1.48);

    // A shallow crown magnifies the center; the much steeper rim bends
    // rays inwards through the thickness of the glass. Keep both within
    // the capture margin in Lens::new, including dispersion.
    let displacement = surface.optics.z * (ray.xy * depth / -ray.z - surface.crown);
    if (glass.debug_mode != 0u) {
        let offset = vec3f(displacement / max(2 * depth, 1) + 0.5, 0.5);
        let debug_color = select(offset, normal * 0.5 + 0.5, glass.debug_mode == 1u);
        return mix(original, vec4f(debug_color, 1), coverage * glass.opacity);
    }
    let transmitted_color = transmitted(pixel, displacement, surface.optics.y);
    let color = mix(transmitted_color, vec4f(glass.tint.rgb, 1), glass.tint.a);

    // Directional reflection plus a local highlight on the bevel nearest
    // the pointer. Pressure concentrates the reflection at the contact.
    // Both backdrop and frame carry encoded RGB in UNORM, not linear light.
    let light = dot(direction, glass.light_direction);
    let edge_mask = saturate(scale + 0.5 - inset) * strength;
    let shine = edge_mask * light * light * select(0.18, 0.42, light > 0);
    let shade = (0.13 - 0.04 * light) * tilt * tilt * (glass.rim / 0.7);
    var reflection = 0.14 * edge_mask * (glass.rim / 0.7) +
        (0.04 + shine + 0.045 * tilt * max(light, 0)) * (surface.optics.w / 0.7);
    let glint = 0.37 * edge_mask + 0.12 * tilt * tilt + 0.045;
    reflection += (1 - reflection) * (surface.glint.x * glint + 0.16 * surface.glint.y);
    // Composite the white reflection over the refracted client pixels.
    let lens = mix(vec4f(color.rgb * (1 - shade), color.a), vec4f(1), reflection);
    return mix(original, lens, coverage * glass.opacity);
}
