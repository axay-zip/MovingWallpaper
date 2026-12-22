#version 300 es
// Places the triangles of engine::scene::mesh, with pixel.glsl.
precision highp float;
layout(location = 0) in vec2 at;
layout(location = 1) in vec2 local;
layout(location = 2) in vec2 reach;
layout(location = 3) in vec2 more; // extra, shape
layout(location = 4) in vec4 colour;
uniform vec2 per_pixel; // the second is below 0 to draw from the top down
out vec2 p_local;
out vec4 p_colour;
flat out vec2 p_reach;
flat out vec2 p_more;

void main() {
    vec2 to = at * abs(per_pixel) - 1.0;
    gl_Position = vec4(to.x, per_pixel.y < 0.0 ? to.y : -to.y, 0.0, 1.0);
    p_local = local;
    p_colour = colour;
    p_reach = reach;
    p_more = more;
}
