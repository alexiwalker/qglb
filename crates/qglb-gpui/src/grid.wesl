import bevy_pbr::render::{
    forward_io::VertexOutput,
    mesh_view_bindings::{lights, view},
    shadows::fetch_directional_shadow,
};

struct Floor {
    ink: vec4<f32>,
    center: vec3<f32>,
    // Distance between lines.
    step: f32,
    // Where the lines have faded out.
    reach: f32,
    lines: f32,
}

@group(constants::MATERIAL_BIND_GROUP) @binding(0) var<uniform> floor_: Floor;

fn line(at: vec2<f32>, step: f32) -> f32 {
    let cell = at / step;
    let width = max(fwidth(cell), vec2(1e-6));
    let near = abs(fract(cell - 0.5) - 0.5) / width;
    // Lines closer together than a few pixels would only shimmer.
    let calm = 1.0 - smoothstep(0.15, 0.5, max(width.x, width.y));
    return (1.0 - min(min(near.x, near.y), 1.0)) * calm;
}

@fragment
fn fragment(in: VertexOutput) -> @location(0) vec4<f32> {
    let at = in.world_position.xz - floor_.center.xz;
    let fade = 1.0 - smoothstep(0.1, 1.0, length(at) / floor_.reach);
    let lines = max(line(at, floor_.step) * 0.3, line(at, floor_.step * 5.0) * 0.6) * fade * floor_.lines;

    var shadow = 0.0;
    for (var i = 0u; i < lights.n_directional_lights; i++) {
        // Only the key light has a shadow map.
        if (lights.directional_lights[i].num_cascades == 0u) {
            continue;
        }
        let view_z = dot(vec4(
            view.view_from_world[0].z,
            view.view_from_world[1].z,
            view.view_from_world[2].z,
            view.view_from_world[3].z,
        ), in.world_position);
        let up = vec3(0.0, 1.0, 0.0);
        shadow = (1.0 - fetch_directional_shadow(i, in.world_position, up, view_z, in.position.xy)) * 0.55 * fade;
    }
    let alpha = shadow + lines * (1.0 - shadow);
    return vec4(floor_.ink.rgb * lines * (1.0 - shadow) / max(alpha, 1e-4), alpha);
}
