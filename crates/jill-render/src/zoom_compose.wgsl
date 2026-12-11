// GPU twin of `compose_zoom_frame`: HUD over, playfield, HUD under, then the palette.
struct ZoomUniform {
    hud: vec2<u32>,
    play: vec2<u32>,
    rect0: vec2<u32>,
    rect1: vec2<u32>,
    play_size: vec2<u32>,
    pad: vec2<u32>,
};

@group(0) @binding(0) var under_tex: texture_2d<u32>;
@group(0) @binding(1) var over0_tex: texture_2d<u32>;
@group(0) @binding(2) var over1_tex: texture_2d<u32>;
@group(0) @binding(3) var play_tex: texture_2d<u32>;
@group(0) @binding(4) var palette_tex: texture_2d<f32>;
@group(0) @binding(5) var<uniform> zu: ZoomUniform;

/// Full-screen triangle.
@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(uv * 2.0 - 1.0, 0.0, 1.0);
}

/// One output pixel, chosen exactly as the CPU loop chooses it.
@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let x = u32(pos.x);
    let y = u32(pos.y);
    let hud = vec2<u32>(x / zu.hud.x, y / zu.hud.y);
    let o0 = textureLoad(over0_tex, hud, 0).r;
    let o1 = textureLoad(over1_tex, hud, 0).r;
    var idx: u32;
    if o0 == o1 {
        idx = o0;
    } else if x >= zu.rect0.x && x < zu.rect1.x && y >= zu.rect0.y && y < zu.rect1.y {
        let p = vec2<u32>(min((x - zu.rect0.x) / zu.play.x, zu.play_size.x - 1u), min((y - zu.rect0.y) / zu.play.y, zu.play_size.y - 1u));
        idx = textureLoad(play_tex, p, 0).r;
    } else {
        idx = textureLoad(under_tex, hud, 0).r;
    }
    return textureLoad(palette_tex, vec2<u32>(idx, 0u), 0);
}
