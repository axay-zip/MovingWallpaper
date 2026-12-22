// Draws the triangles of engine::scene::mesh, as draw/scene.hlsl does on
// Windows. Compiled when a scene starts.
#include <metal_stdlib>
using namespace metal;

struct Corner {
    float2 at;
    float2 local;
    float2 reach;
    float2 more;    // extra, shape
    ushort4 colour;
};

struct Pixel {
    float4 at [[position]];
    float2 local;
    float4 colour;
    float2 reach [[flat]];
    float2 more [[flat]];
};

vertex Pixel corner(uint id [[vertex_id]],
                    const device Corner *corners [[buffer(0)]],
                    constant float2 &per_pixel [[buffer(1)]]) {
    Corner c = corners[id];
    Pixel p;
    p.at = float4(c.at.x * per_pixel.x - 1, 1 - c.at.y * per_pixel.y, 0, 1);
    p.local = c.local;
    p.colour = float4(c.colour) / 65535;
    p.reach = c.reach;
    p.more = c.more;
    return p;
}

fragment float4 pixel(Pixel p [[stage_in]], texture2d<float> front [[texture(0)]]) {
    float extra = p.more.x;
    int shape = int(p.more.y + 0.5);
    if (shape == 4) {
        // The clock or calendar, already with its colours multiplied.
        return front.read(uint2(p.local));
    }
    float cover;
    if (shape == 0) {
        cover = p.local.x;
    } else if (shape == 1) {
        cover = pow(saturate(1 - length(p.local)), 1.55);
    } else if (shape == 2) {
        float2 at = p.local + 0.0001;
        float f = length(at / p.reach);
        float d = f * (f - 1) / length(at / (p.reach * p.reach));
        if (extra > 0) {
            d = abs(d) - extra / 2;
        }
        cover = saturate(0.5 - d);
    } else {
        float2 q = abs(p.local) - p.reach + extra;
        float d = length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - extra;
        cover = saturate(0.5 - d);
    }
    float solid = p.colour.a * cover;
    float3 light = p.colour.rgb * solid;
    if (shape <= 1 && solid > 0) {
        // Less than one step of colour, so wide soft gradients show no bands.
        float noise = fract(52.9829189 * fract(dot(p.at.xy, float2(0.06711056, 0.00583715))));
        light += (noise - 0.5) * 0.98 / 255;
    }
    return float4(light, solid);
}
