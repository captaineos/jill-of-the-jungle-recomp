struct ScaleUniform {
    scale: vec2<f32>,
    offset: vec2<f32>,
    scanline_strength: f32,
    whole_pixels: f32,
    scanline_pitch: f32,
    scanline_top: f32,
    raster: vec2<f32>,
    dark_scale: f32,
    pad: f32,
    // Zoom playfield rows (top, bottom, rows per world pixel, 0) in texture rows; z = 0 without zoom.
    play_rows: vec4<f32>,
};

@group(0) @binding(0)
var frame_texture: texture_2d<f32>;

@group(0) @binding(1)
var frame_sampler: sampler;

@group(0) @binding(2)
var<uniform> scale_uniform: ScaleUniform;

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vertex_index: u32) -> VertexOut {
    var positions = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(1.0, -1.0),
        vec2<f32>(-1.0, 1.0),
        vec2<f32>(-1.0, 1.0),
        vec2<f32>(1.0, -1.0),
        vec2<f32>(1.0, 1.0),
    );

    var uvs = array<vec2<f32>, 6>(
        vec2<f32>(0.0, 1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(0.0, 0.0),
        vec2<f32>(0.0, 0.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(1.0, 0.0),
    );

    var out: VertexOut;
    let position = positions[vertex_index];
    out.position = vec4<f32>(position * scale_uniform.scale + scale_uniform.offset, 0.0, 1.0);
    out.uv = uvs[vertex_index];
    return out;
}

// Beam width of one VGA scan line, in scan lines (Gaussian sigma).
const BEAM_SIGMA: f32 = 0.5;

/// Brightness at scan-line position `l` from the beam there and its two neighbours, peak 1.
fn beam(l: f32) -> f32 {
    let f = fract(l) - 0.5;
    var sum = 0.0;
    for (var k = -1; k <= 1; k++) {
        let d = (f - f32(k)) / BEAM_SIGMA;
        sum += exp(-d * d);
    }
    let edge = 1.0 / (BEAM_SIGMA * BEAM_SIGMA);
    return sum / (1.0 + 2.0 * exp(-edge));
}

// Scanline filters. Dark: VGA line doubling with the doubled line black; each game row of n screen
// rows shows its top ceil(n/2) rows. VGA: both doubled lines drawn as soft Gaussian beams.
@fragment
fn fs_main(in: VertexOut) -> @location(0) vec4<f32> {
    // Row position in game pixels: HUD rows, or world rows inside a zoom playfield (whole-pixel camera).
    let rows = scale_uniform.play_rows;
    let tex_y = in.uv.y * f32(textureDimensions(frame_texture).y);
    let hud_y = in.uv.y * scale_uniform.raster.y;
    let world_y = (tex_y - rows.x) / max(rows.z, 1.0);
    // Derivatives are taken before any branch (uniform control flow).
    let d_hud = fwidth(hud_y);
    let d_world = fwidth(world_y);
    let in_play = rows.z > 0.0 && tex_y >= rows.x && tex_y < rows.y;
    let game_y = select(hud_y, world_y, in_play);
    let step = max(select(d_hud, d_world, in_play), 0.0001);
    if scale_uniform.dark_scale > 0.0 {
        let n = max(1.0, round(1.0 / step));
        if floor(fract(game_y) * n) < ceil(n * 0.5) {
            let dims = vec2<i32>(textureDimensions(frame_texture));
            let cell = clamp(vec2<i32>(in.uv * vec2<f32>(dims)), vec2<i32>(0), dims - 1);
            return vec4<f32>(textureLoad(frame_texture, cell, 0).rgb, 1.0);
        }
        return vec4<f32>(0.0, 0.0, 0.0, 1.0);
    }
    let color = fs_flat(in);
    if scale_uniform.scanline_strength > 0.0 {
        // Two scan lines per game row; average the beam over this screen row's footprint.
        let l = game_y * 2.0;
        let w = step * 2.0;
        var lit = 0.0;
        for (var i = 0; i < 4; i++) {
            lit += beam(l + (f32(i) + 0.5) * 0.25 * w - 0.5 * w);
        }
        return vec4<f32>(color.rgb * (lit * 0.25), color.a);
    }
    return color;
}

/// Sharp picture: nearest texels when whole pixels, else edge-blended fit scaling.
fn fs_flat(in: VertexOut) -> vec4<f32> {
    let size = vec2<f32>(textureDimensions(frame_texture));
    let texel = in.uv * size;
    let pixel = clamp(fwidth(texel), vec2<f32>(0.0001), vec2<f32>(1.0));
    let fraction = fract(texel) - 0.5;
    // In fit mode only the boundary of a source texel blends. This keeps
    // pixel interiors crisp as edges move across a fractional output grid.
    let interior = (1.0 - pixel) * 0.5;
    let filtered = floor(texel) + 0.5 + (fraction - clamp(fraction, -interior, interior)) / pixel;
    var color = textureSampleLevel(frame_texture, frame_sampler, filtered / size, 0.0);
    if scale_uniform.whole_pixels > 0.5 {
        let cell = clamp(vec2<i32>(texel), vec2<i32>(0), vec2<i32>(textureDimensions(frame_texture)) - 1);
        color = textureLoad(frame_texture, cell, 0);
    }
    return color;
}
