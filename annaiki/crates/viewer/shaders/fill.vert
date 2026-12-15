#version 460
#include "common.glsl"

layout(location = 0) out vec2 map; // map px from the view centre

void main() {
    vec2 p = vec2(load_point(gl_VertexIndex));
    map = pc.origin + p * pc.scale;
    gl_Position = project(map);
}
