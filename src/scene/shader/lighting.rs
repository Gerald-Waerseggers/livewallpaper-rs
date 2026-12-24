//! The function that shaders get with `#require LightingV1`.
//!
//! It adds up what all lights do to one pixel. How a surface reflects a light is up to the functions in the file
//! `common_pbr_2.h` of Wallpaper Engine, which all of these shaders include.

use std::fmt::Write;

const PARAMETERS: &str = "vec3 color, vec3 normal, vec3 viewVector, vec3 specularTint, vec3 ambient, \
    float roughness, float metallic";

/// `combos` says for how many lights there has to be room.
pub fn source(combos: &[(String, i32)]) -> String {
    let count = |name: &str| combos.iter().find(|(known, _)| known == name).map_or(0, |(_, value)| *value);
    let (lamps, suns) = (count("LAMPS"), count("LIGHTS_DIRECTIONAL"));
    let mut source = String::new();
    if lamps > 0 {
        for name in ["Origin", "Color", "Direction", "Extra"] {
            let _ = writeln!(source, "uniform vec4 g_LCluster_{name}[{lamps}];");
        }
    }
    if suns > 0 {
        for name in ["Color", "Direction"] {
            let _ = writeln!(source, "uniform vec4 g_LDirectional_{name}[{suns}];");
        }
    }
    if lamps + suns > 0 {
        source.push_str("uniform vec4 g_LCluster_Counts;\n");
    }
    let _ = write!(
        source,
        "vec3 PerformLighting_V1(vec3 worldPos, vec3 shadowPos, float shadowBias, {PARAMETERS})\n{{\n\
         vec3 light = CAST3(0.0);\n"
    );
    // Scripts may add more lights than there is room for.
    if lamps > 0 {
        source.push_str(&LAMPS.replace("ROOM", &lamps.to_string()));
    }
    if suns > 0 {
        source.push_str(&SUNS.replace("ROOM", &suns.to_string()));
    }
    let _ = write!(
        source,
        "return light;\n}}\n\
         vec3 PerformLighting_V1(vec3 worldPos, {PARAMETERS})\n{{\n\
         return PerformLighting_V1(worldPos, worldPos, 0.0, color, normal, viewVector, specularTint, ambient, \
         roughness, metallic);\n}}\n"
    );
    source
}

const LAMPS: &str = "\
int spots = int(g_LCluster_Counts.x);
int lamps = spots + int(g_LCluster_Counts.y);
for (int i = 0; i < ROOM; ++i)
{
    if (i >= lamps)
        break;
    vec4 origin = g_LCluster_Origin[i];
    vec4 direction = g_LCluster_Direction[i];
    vec3 shine = g_LCluster_Color[i].rgb;
    vec3 delta;
    if (i < spots)
    {
        delta = origin.xyz - worldPos;
        shine *= smoothstep(0.0, 1.0, -dot(normalize(delta), direction.xyz) * direction.w + g_LCluster_Extra[i].x);
    }
    else
    {
        delta = PointSegmentDelta(worldPos, origin.xyz, direction.xyz);
    }
    light += ComputePBRLightShadow(normal, delta, viewVector, color, shine, origin.w, g_LCluster_Color[i].w,
        specularTint, ambient, roughness, metallic, 1.0);
}
";

const SUNS: &str = "\
int suns = int(g_LCluster_Counts.z);
for (int j = 0; j < ROOM; ++j)
{
    if (j >= suns)
        break;
    light += ComputePBRLightShadowInfinite(normal, g_LDirectional_Direction[j].xyz, viewVector, color,
        g_LDirectional_Color[j].rgb, specularTint, ambient, roughness, metallic, 1.0);
}
";
