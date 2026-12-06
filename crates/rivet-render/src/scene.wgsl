// Opaque meshes: textured materials, sun + shadow, hemispheric ambient, specular, height fog.



struct MaterialParams {
    // x = specular strength, y = gloss exponent, z = triplanar scale (1/m)
    m: array<vec4<f32>, 48>,
};

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var materials: texture_2d_array<f32>;
@group(0) @binding(2) var samp: sampler;
@group(0) @binding(3) var shadow_map: texture_depth_2d;
@group(0) @binding(4) var shadow_samp: sampler_comparison;
@group(0) @binding(5) var<uniform> mats: MaterialParams;
@group(0) @binding(6) var clouds: texture_2d<f32>;


struct VsIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) material: u32,
};

struct VsOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) color: vec4<f32>,
    @location(4) @interpolate(flat) material: u32,
    @location(5) light_pos: vec4<f32>,
};

const FLAG_TRIPLANAR_B: u32 = 1u;
const FLAG_UNTEXTURED: u32 = 2u;
const FLAG_EMISSIVE: u32 = 4u;
const FLAG_DITHER: u32 = 8u;

@vertex
fn vs_main(v: VsIn) -> VsOut {
    let world = obj.model * posed(vec4<f32>(v.pos, 1.0), v.material);
    var o: VsOut;
    o.clip = g.view_proj * world;
    o.world = world.xyz;
    o.normal = normalize((obj.model * posed(vec4<f32>(v.normal, 0.0), v.material)).xyz);
    o.uv = v.uv;
    o.color = vec4<f32>(pow(v.color.rgb, vec3<f32>(2.2)) * obj.tint.rgb, v.color.a);
    o.material = v.material;
    o.light_pos = g.light_view_proj * world;
    return o;
}

fn shadow_factor(lp: vec4<f32>, n: vec3<f32>) -> f32 {
    let p = lp.xyz / lp.w;
    let uv = vec2<f32>(p.x * 0.5 + 0.5, -p.y * 0.5 + 0.5);
    if (uv.x <= 0.0 || uv.x >= 1.0 || uv.y <= 0.0 || uv.y >= 1.0 || p.z >= 1.0) {
        return 1.0;
    }
    let texel = g.sun_dir.w;
    let ndl = max(dot(n, -g.sun_dir.xyz), 0.0);
    // A few centimeters (more at grazing light), so karts don't float above detached shadows.
    let bias = (0.03 + 0.12 * (1.0 - ndl)) * g.fog_params.y;
    var sum = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            sum += textureSampleCompareLevel(shadow_map, shadow_samp, uv + vec2<f32>(f32(x), f32(y)) * texel, p.z - bias);
        }
    }
    return sum / 9.0;
}

fn triplanar(layer: i32, world: vec3<f32>, n: vec3<f32>, scale: f32, dwdx: vec3<f32>, dwdy: vec3<f32>) -> vec3<f32> {
    var w = pow(abs(n), vec3<f32>(4.0));
    w = w / (w.x + w.y + w.z);
    let x = textureSampleGrad(materials, samp, world.zy * scale, layer, dwdx.zy * scale, dwdy.zy * scale).rgb;
    let y = textureSampleGrad(materials, samp, world.xz * scale, layer, dwdx.xz * scale, dwdy.xz * scale).rgb;
    let z = textureSampleGrad(materials, samp, world.xy * scale, layer, dwdx.xy * scale, dwdy.xy * scale).rgb;
    return x * w.x + y * w.y + z * w.z;
}

fn atmospheric_fog(color: vec3<f32>, world: vec3<f32>) -> vec3<f32> {
    let d = length(g.eye.xyz - world);
    let height_term = exp(-max(world.y, 0.0) * g.fog_params.x);
    let fog_amount = 1.0 - exp(-g.fog.a * d * height_term);
    let toward_sun = pow(max(dot(normalize(world - g.eye.xyz), -g.sun_dir.xyz), 0.0), 8.0);
    let fog_color = mix(g.fog.rgb, g.fog.rgb + g.sun_color.rgb * 0.2, toward_sun);
    return mix(color, fog_color, fog_amount);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    var n = normalize(in.normal);
    // Derivatives in uniform control flow, used by the gradient samples below.
    let duvdx = dpdx(in.uv);
    let duvdy = dpdy(in.uv);
    let dwdx = dpdx(in.world);
    let dwdy = dpdy(in.world);

    // Screen-door transparency (ghosts): drop half the pixels in a 2×2 checker.
    if (((in.material >> 16u) & FLAG_DITHER) != 0u) {
        let p = vec2<u32>(in.clip.xy);
        if (((p.x + p.y) & 1u) == 0u) {
            discard;
        }
    }
    let la = i32(in.material & 255u);
    let lb = i32((in.material >> 8u) & 255u);
    let flags = in.material >> 16u;
    var albedo = vec3<f32>(1.0);
    if ((flags & FLAG_UNTEXTURED) == 0u) {
        let a = textureSampleGrad(materials, samp, in.uv, la, duvdx, duvdy).rgb;
        var b = a;
        if (in.color.a > 0.001) {
            if ((flags & FLAG_TRIPLANAR_B) != 0u) {
                b = triplanar(lb, in.world, n, mats.m[lb].z, dwdx, dwdy);
            } else {
                b = textureSampleGrad(materials, samp, in.uv, lb, duvdx, duvdy).rgb;
            }
        }
        albedo = mix(a, b, in.color.a);
    }
    // Reconstruct shallow relief from the filtered color texture in world space.
    // The same mip level drives color and relief as a surface recedes.
    let height = dot(albedo, vec3<f32>(0.2126, 0.7152, 0.0722));
    let tx = cross(dwdy, n);
    let ty = cross(n, dwdx);
    let det = dot(dwdx, tx);
    let gradient = (tx * dpdx(height) + ty * dpdy(height)) * sign(det) / max(abs(det), 0.000001);
    let mp = mats.m[la];
    var spec_tint = vec3<f32>(mp.x);
    var gloss = mp.y;
    var diffuse = 1.0;
    if (mp.w > 0.0 && (flags & FLAG_UNTEXTURED) == 0u) {
        let surface = textureSampleGrad(materials, samp, in.uv, i32(mp.w) - 1, duvdx, duvdy);
        let xy = surface.rg * 2.0 - 1.0;
        let uv_det = duvdx.x * duvdy.y - duvdx.y * duvdy.x;
        let raw_t = (dwdx * duvdy.y - dwdy * duvdx.y) * sign(uv_det);
        let tangent = raw_t - n * dot(n, raw_t);
        if (dot(tangent, tangent) > 1e-14 && abs(uv_det) > 1e-12) {
            let t = normalize(tangent);
            let raw_b = (dwdy * duvdx.x - dwdx * duvdy.x) * sign(uv_det);
            let b = cross(n, t) * sign(dot(cross(n, t), raw_b));
            n = normalize(t * xy.x + b * xy.y + n * sqrt(max(0.001, 1.0 - dot(xy, xy))));
        }
        gloss = mix(96.0, 5.0, surface.b);
        spec_tint = mix(vec3<f32>(0.12), albedo * in.color.rgb, surface.a) * (1.0 - 0.65 * surface.b);
        diffuse = 1.0 - 0.70 * surface.a;
    } else {
        n = normalize(n - gradient * min(0.034, 0.26 / max(length(gradient), 0.001)));
    }
    albedo = albedo * in.color.rgb;
    if ((flags & FLAG_EMISSIVE) != 0u) {
        // Self-lit (boost pads, lights): bright enough to feed the bloom.
        return vec4<f32>(atmospheric_fog(albedo * 6.0, in.world), 1.0);
    }

    let l = -g.sun_dir.xyz;
    let ndl = max(dot(n, l), 0.0);
    let sh = shadow_factor(in.light_pos, n);
    let v = normalize(g.eye.xyz - in.world);
    let h = normalize(l + v);
    let spec = spec_tint * pow(max(dot(n, h), 0.0), gloss) * ndl;
    let sky_ambient = mix(g.sky_horizon.rgb, g.sky_zenith.rgb, 0.5);
    let hemi = mix(g.ambient_ground.rgb, sky_ambient, n.y * 0.5 + 0.5);
    var color = albedo * diffuse * (g.sun_color.rgb * ndl * sh + hemi) + g.sun_color.rgb * spec * sh;

    let grazing = pow(1.0 - clamp(dot(n, v), 0.0, 1.0), 3.0);
    let reflection = mix(g.sky_horizon.rgb, g.sky_zenith.rgb, clamp(reflect(-v, n).y, 0.0, 1.0));
    color += reflection * spec_tint * grazing * 0.8;

    color = atmospheric_fog(color, in.world);
    return vec4<f32>(color, 1.0);
}

// ---------------------------------------------------------------------------------------------
// Sky: gradient, sun disk and glow, two layers of drifting clouds. Drawn after opaque geometry at
// the far plane so only uncovered pixels pay for it.

struct SkyOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) ndc: vec2<f32>,
};

@vertex
fn vs_sky(@builtin(vertex_index) i: u32) -> SkyOut {
    let xy = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0;
    var o: SkyOut;
    o.clip = vec4<f32>(xy, 1.0, 1.0);
    o.ndc = xy;
    return o;
}

@fragment
fn fs_sky(in: SkyOut) -> @location(0) vec4<f32> {
    let far = g.inv_view_proj * vec4<f32>(in.ndc, 1.0, 1.0);
    let dir = normalize(far.xyz / far.w - g.eye.xyz);
    let up = dir.y;
    let l = -g.sun_dir.xyz;

    var sky = mix(g.sky_horizon.rgb, g.sky_zenith.rgb, pow(clamp(up, 0.0, 1.0), 0.45));
    sky = mix(sky, g.fog.rgb, smoothstep(0.0, -0.25, up));

    let cos_sun = dot(dir, l);
    let disk = smoothstep(0.99955, 0.99975, cos_sun) * 60.0;
    let glow = pow(max(cos_sun, 0.0), 300.0) * 3.0 + pow(max(cos_sun, 0.0), 12.0) * 0.35;
    sky = sky + g.sun_color.rgb * (disk + glow);

    // Stars: sparse hashed points, twinkling, fading toward the horizon.
    if (g.sky_zenith.w > 0.0 && up > 0.0) {
        let longitude = atan2(dir.z, dir.x);
        let wave = 0.23 + 0.09 * sin(3.0 * longitude) + 0.045 * sin(7.0 * longitude + g.eye.w * 0.045);
        let band = up - wave;
        let curtain = exp(-abs(band) * select(53.0, 13.0, band > 0.0));
        let folds = 0.70 + 0.18 * sin(37.0 * longitude + 4.5 * sin(9.0 * longitude) + up * 19.0) + 0.12 * sin(83.0 * longitude - up * 33.0);
        let aurora = mix(vec3<f32>(0.02, 0.45, 0.39), vec3<f32>(0.28, 0.08, 0.55), smoothstep(0.0, 0.13, band));
        sky += 0.53 * aurora * curtain * folds * smoothstep(0.4, 1.0, g.sky_zenith.w);
        let cell = floor(dir * 420.0);
        let h = fract(sin(dot(cell, vec3<f32>(12.9898, 78.233, 37.719))) * 43758.5453);
        let twinkle = 0.7 + 0.3 * sin(g.eye.w * 3.0 + h * 40.0);
        let star = step(0.9965, h) * twinkle * smoothstep(0.0, 0.25, up);
        sky = sky + vec3<f32>(0.9, 0.95, 1.0) * star * g.sky_zenith.w * 3.0;
    }

    if (up > 0.0) {
        let t = g.eye.w;
        let proj = dir.xz / (up + 0.12);
        let n1 = textureSampleLevel(clouds, samp, proj * 0.22 + vec2<f32>(t * 0.0025, t * 0.0011), 0.0).r;
        let n2 = textureSampleLevel(clouds, samp, proj * 0.61 - vec2<f32>(t * 0.004, 0.0), 0.0).r;
        let n = n1 * 0.7 + n2 * 0.3;
        let coverage = g.sky_horizon.w;
        let density = smoothstep(1.0 - coverage, 1.0 - coverage + 0.35, n) * smoothstep(0.0, 0.18, up);
        let lit = 0.75 + 0.35 * pow(max(cos_sun, 0.0), 4.0);
        let cloud = mix(vec3<f32>(0.62, 0.66, 0.74), vec3<f32>(1.0, 0.98, 0.95), n2) * lit * 1.35;
        sky = mix(sky, cloud * (0.32 * g.sun_color.rgb + 0.2 * g.sky_horizon.rgb), density * 0.9);
    }
    return vec4<f32>(sky, 1.0);
}

// ---------------------------------------------------------------------------------------------
// Particles: camera-facing soft discs, instanced. Additive (sparks, flames) or alpha (dust).

struct ParticleIn {
    @location(0) pos: vec3<f32>,
    @location(1) size: f32,
    @location(2) color: vec4<f32>,
};

struct ParticleOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) local: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) world: vec3<f32>,
};

@vertex
fn vs_particle(@builtin(vertex_index) vi: u32, p: ParticleIn) -> ParticleOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, -1.0), vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0), vec2<f32>(1.0, 1.0), vec2<f32>(-1.0, 1.0),
    );
    let c = corners[vi];
    let world = p.pos + (g.cam_right.xyz * c.x + g.cam_up.xyz * c.y) * (p.size * 0.5);
    var o: ParticleOut;
    o.clip = g.view_proj * vec4<f32>(world, 1.0);
    o.local = c;
    o.color = p.color;
    o.world = world;
    return o;
}

fn particle_fog(world: vec3<f32>) -> f32 {
    let d = length(g.eye.xyz - world);
    return exp(-g.fog.a * d);
}

@group(1) @binding(1) var scene_depth: texture_depth_2d;

// Inverse projection recovers the view-space distance of the opaque surface.
fn soft_intersection(pixel: vec4<f32>) -> f32 {
    let z = textureLoad(scene_depth, vec2<i32>(pixel.xy), 0);
    let uv = pixel.xy / vec2<f32>(textureDimensions(scene_depth));
    let ndc = uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0);
    let surface = g.inv_view_proj * vec4<f32>(ndc, z, 1.0);
    let gap = 1.0 / max(surface.w, 1e-7) - 1.0 / pixel.w;
    return smoothstep(0.0, 0.55, gap);
}

@fragment
fn fs_particle_add(in: ParticleOut) -> @location(0) vec4<f32> {
    let r2 = dot(in.local, in.local);
    let a = clamp(1.0 - r2, 0.0, 1.0);
    let glow = a * a * in.color.a * particle_fog(in.world) * soft_intersection(in.clip);
    return vec4<f32>(in.color.rgb * glow, 0.0);
}

@fragment
fn fs_particle_alpha(in: ParticleOut) -> @location(0) vec4<f32> {
    let r2 = dot(in.local, in.local);
    let a = (1.0 - smoothstep(0.2, 1.0, r2)) * in.color.a * soft_intersection(in.clip);
    let lit = in.color.rgb * (0.55 + 0.45 * max(-g.sun_dir.y, 0.0));
    let f = particle_fog(in.world);
    return vec4<f32>(mix(g.fog.rgb, lit, f), a);
}
