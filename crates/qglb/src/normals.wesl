import bevy_pbr::render::forward_io::VertexOutput;

@fragment
fn fragment(in: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let normal = normalize(in.world_normal) * select(-1.0, 1.0, front);
    let color = normal * 0.5 + 0.5;
    return vec4(color * color, 1.0);
}
