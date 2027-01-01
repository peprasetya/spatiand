#version 450
layout(binding = 0) uniform texture2D picture;
layout(binding = 1) uniform sampler filtering;
layout(push_constant) uniform Quad {
    mat4 mvp;
    vec4 uv_rect;
    vec4 flags;
} q;
layout(location = 0) in vec2 uv;
layout(location = 0) out vec4 colour;

// A linear colour as sRGB stores it.
vec3 encoded(vec3 c) {
    return mix(1.055 * pow(max(c, vec3(0.0031308)), vec3(1.0 / 2.4)) - 0.055, c * 12.92, lessThanEqual(c, vec3(0.0031308)));
}

void main() {
    vec4 c = texture(sampler2D(picture, filtering), uv);
    // An sRGB picture on a canvas that stores what it is given as it is: what was decoded as it was
    // read is encoded again -- the colour itself, which a premultiplied picture's is not.
    if (q.flags.z > 0.5) {
        bool premultiplied = q.flags.x > 0.5 && q.flags.y < 0.5;
        float a = premultiplied ? max(c.a, 0.0001) : 1.0;
        c.rgb = encoded(c.rgb / a) * a;
    }
    if (q.flags.x < 0.5) {
        c.a = 1.0;
    } else if (q.flags.y > 0.5) {
        c.rgb *= c.a;
    }
    colour = c;
}
