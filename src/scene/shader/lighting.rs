//! The function that shaders get with `#require LightingV1`.

/// `combos` says how many lights of each kind there are.
pub fn source(_combos: &[(String, i32)]) -> String {
    "vec3 PerformLighting_V1(vec3 worldPos, vec3 color, vec3 normal, vec3 viewVector, vec3 specularTint, vec3 ambient, \
     float roughness, float metallic) { return CAST3(0.0); }\n"
        .to_owned()
}
