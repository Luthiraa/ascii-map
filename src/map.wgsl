struct Camera {
    x: vec4<f32>,
    y: vec4<f32>,
    z: vec4<f32>,
    depth_bias: f32,
    flat: u32,
}

@group(0) @binding(0) var<uniform> camera: Camera;

struct RasterVertex {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) material: u32,
}

@vertex
fn project(
    @location(0) point: vec3<f32>,
    @location(1) material: u32,
    @location(2) bias: f32,
) -> RasterVertex {
    let p = vec4<f32>(point, 1.0);
    var surface = material;
    if camera.flat != 0u && material >= 10u {
        surface = (material & 224u) | 9u;
    }
    return RasterVertex(
        vec4<f32>(dot(camera.x, p), dot(camera.y, p), dot(camera.z, p) - bias * camera.depth_bias, 1.0),
        surface,
    );
}

@fragment
fn rasterize(in: RasterVertex) -> @location(0) u32 {
    return in.material;
}
