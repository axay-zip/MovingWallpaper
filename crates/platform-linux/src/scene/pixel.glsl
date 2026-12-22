#version 300 es
// Colours the triangles of engine::scene::mesh, as the shaders for Windows and
// the Mac do.
precision highp float;
uniform highp sampler2D front;
in vec2 p_local;
in vec4 p_colour;
flat in vec2 p_reach;
flat in vec2 p_more;
out vec4 result;

void main() {
    float extra = p_more.x;
    int shape = int(p_more.y + 0.5);
    if (shape == 4) {
        // The clock or calendar, blue first and already with its colours
        // multiplied.
        result = texelFetch(front, ivec2(p_local), 0).bgra;
        return;
    }
    float cover;
    if (shape == 0) {
        cover = p_local.x;
    } else if (shape == 1) {
        cover = pow(clamp(1.0 - length(p_local), 0.0, 1.0), 1.55);
    } else if (shape == 2) {
        vec2 at = p_local + 0.0001;
        float f = length(at / p_reach);
        float d = f * (f - 1.0) / length(at / (p_reach * p_reach));
        if (extra > 0.0) {
            d = abs(d) - extra / 2.0;
        }
        cover = clamp(0.5 - d, 0.0, 1.0);
    } else {
        vec2 q = abs(p_local) - p_reach + extra;
        float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - extra;
        cover = clamp(0.5 - d, 0.0, 1.0);
    }
    float solid = p_colour.a * cover;
    vec3 light = p_colour.rgb * solid;
    if (shape <= 1 && solid > 0.0) {
        // Less than one step of colour, so wide soft gradients show no bands.
        float noise = fract(52.9829189 * fract(dot(gl_FragCoord.xy, vec2(0.06711056, 0.00583715))));
        light += (noise - 0.5) * 0.98 / 255.0;
    }
    result = vec4(light, solid);
}
