// Draws the triangles of engine::scene::mesh. Compiled when a scene starts.

cbuffer Picture : register(b0) {
    float2 per_pixel;   // 2 / size of the picture
    float2 unused;
};

Texture2D front : register(t0);

struct Corner {
    float2 at : AT;
    float2 local : LOCAL;
    float2 reach : REACH;
    float2 more : MORE;      // extra, shape
    float4 colour : COLOUR;
};

struct Pixel {
    float4 at : SV_Position;
    float2 local : LOCAL;
    float4 colour : COLOUR;
    nointerpolation float2 reach : REACH;
    nointerpolation float2 more : MORE;
};

Pixel corner(Corner c) {
    Pixel p;
    p.at = float4(c.at.x * per_pixel.x - 1, 1 - c.at.y * per_pixel.y, 0, 1);
    p.local = c.local;
    p.colour = c.colour;
    p.reach = c.reach;
    p.more = c.more;
    return p;
}

float4 pixel(Pixel p) : SV_Target {
    float extra = p.more.x;
    int shape = (int)(p.more.y + 0.5);
    if (shape == 4) {
        // The clock or calendar, already with its colours multiplied.
        return front.Load(int3(p.local, 0));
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
        float d = length(max(q, 0)) + min(max(q.x, q.y), 0) - extra;
        cover = saturate(0.5 - d);
    }
    float solid = p.colour.a * cover;
    float3 light = p.colour.rgb * solid;
    if (shape <= 1 && solid > 0) {
        // Less than one step of colour, so wide soft gradients show no bands.
        float noise = frac(52.9829189 * frac(dot(p.at.xy, float2(0.06711056, 0.00583715))));
        light += (noise - 0.5) * 0.98 / 255;
    }
    return float4(light, solid);
}
