//! Turns the shaders of Wallpaper Engine into HLSL.
//!
//! They are written in a mixture: the types and the `attribute`, `varying` and `uniform` declarations of GLSL with the
//! functions of HLSL. The types become `#define`s, and what a shader receives and passes on becomes structures. The
//! `varying`s also stay behind as global variables, because any function may use them. A small `main` around the
//! original one copies them in and out.

use super::preprocess::number;
use crate::Result;
use std::collections::HashMap;
use std::fmt::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Vertex,
    Geometry,
    Pixel,
}

impl Stage {
    pub fn profile(self) -> &'static str {
        match self {
            Self::Vertex => "vs_5_0",
            Self::Geometry => "gs_5_0",
            Self::Pixel => "ps_5_0",
        }
    }
}

/// A `varying` or an `attribute`.
#[derive(Clone, Debug, PartialEq)]
pub struct Variable {
    pub name: String,
    pub kind: String,
    /// The number of elements, for an array.
    pub count: Option<usize>,
}

impl Variable {
    /// The number of values in one element, for the types that are not matrices.
    fn width(&self) -> Option<usize> {
        match self.kind.as_str() {
            "float" | "int" | "uint" => Some(1),
            kind => kind.strip_prefix("uvec").or(kind.strip_prefix("ivec")).or(kind.strip_prefix("vec"))?.parse().ok(),
        }
    }

    fn registers(&self) -> usize {
        let rows = match self.kind.as_str() {
            "mat3" => 3,
            "mat4" | "mat4x3" => 4,
            _ => 1,
        };
        rows * self.count.unwrap_or(1)
    }

    fn declaration(&self) -> String {
        let count = self.count.map(|count| format!("[{count}]")).unwrap_or_default();
        format!("{} {}{count}", self.kind, self.name)
    }

    /// Numbers that are not fractions cannot be blended between the corners of a triangle.
    fn whole(&self) -> bool {
        self.kind.starts_with(['i', 'u'])
    }
}

pub struct Translated {
    pub hlsl: String,
    /// What the shader reads from the vertices.
    pub attributes: Vec<Variable>,
    /// What it passes on to the next stage.
    pub outputs: Vec<Variable>,
}

/// What the types and functions of the shaders are called in HLSL.
const PRELUDE: &str = "\
#define vec2 float2
#define vec3 float3
#define vec4 float4
#define bvec2 bool2
#define bvec3 bool3
#define bvec4 bool4
#define ivec2 int2
#define ivec3 int3
#define ivec4 int4
#define uvec2 uint2
#define uvec3 uint3
#define uvec4 uint4
#define mat2 float2x2
#define mat3 float3x3
#define mat4 float4x4
#define mat4x3 float4x3
#define mediump
#define lowp
#define highp
#define mix lerp
#define mod(x, y) ((x) - (y) * floor((x) / (y)))
#define matrixCompMult(x, y) ((x) * (y))
#define lessThan(x, y) ((x) < (y))
#define lessThanEqual(x, y) ((x) <= (y))
#define greaterThan(x, y) ((x) > (y))
#define greaterThanEqual(x, y) ((x) >= (y))
#define equal(x, y) ((x) == (y))
#define notEqual(x, y) ((x) != (y))
#define HINT_LOOP [loop]
#define CASTI(x) ((int)(x))
#define CASTU(x) ((uint)(x))
#define CASTF(x) ((float)(x))
#define CAST2(x) ((float2)(x))
#define CAST3(x) ((float3)(x))
#define CAST4(x) ((float4)(x))
#define CAST4U(x) ((uint4)(x))
#define CAST3X3(x) ((float3x3)(x))
#define DECLARE_SAMPLER2D_PARAMETER(t) Texture2D t, SamplerState t##SamplerState
#define MAKE_SAMPLER2D_ARGUMENT(t) t, t##SamplerState
#define DECLARE_SAMPLER2D_COMPARE_PARAMETER(t) Texture2D t, SamplerComparisonState t##SamplerComparisonState
#define MAKE_SAMPLER2D_COMPARE_ARGUMENT(t) t, t##SamplerComparisonState
#define texSample2D(s, u) s.Sample(s##SamplerState, u)
#define texSample2DLod(s, u, m) s.SampleLevel(s##SamplerState, u, m)
#define texSample2DGrad(s, u, dx, dy) s.SampleGrad(s##SamplerState, (u), (dx), (dy))
#define texSample2DCompare(s, u, d) s.SampleCmpLevelZero(s##SamplerComparisonState, u, d)
#define texSample3D(s, u) s.Sample(s##SamplerState, u)
#define texSample2DBackBuffer(s, u, r) texSample2D(s, (u))
#define texLoad2D(s, u, r) s.Load(int3((u) * (r), 0))
#define MapTexCoordToFrameBuffer(u) (u)
#define MapNDCToFrameBuffer(n) ((n) * float2(0.5, -0.5) + 0.5)
#define MapEffectSpaceToFrameBuffer MapNDCToFrameBuffer
";

/// The macros above that a shader sometimes defines as a function of its own.
const REPLACEABLE: [&str; 9] = [
    "mod",
    "mix",
    "equal",
    "notEqual",
    "lessThan",
    "lessThanEqual",
    "greaterThan",
    "greaterThanEqual",
    "matrixCompMult",
];

/// The names for the values of a vertex. The rest of the attribute's name says which type it has.
/// The name that Direct3D uses for something that the shader reads from the corners of a mesh.
pub fn semantic(attribute: &str) -> Option<String> {
    let name = attribute.strip_prefix("a_")?;
    if let Some(rest) = name.strip_prefix("TexCoord") {
        let set = rest.rsplit_once('C').map_or(Some(0), |(_, number)| number.parse::<u32>().ok())?;
        return Some(format!("TEXCOORD{set}"));
    }
    Some(match name {
        "Position" | "PositionVec4" => "POSITION0".to_owned(),
        "PositionC1" => "POSITION1".to_owned(),
        "Normal" => "NORMAL0".to_owned(),
        "Tangent4" => "TANGENT0".to_owned(),
        "Color" | "Color4u" => "COLOR0".to_owned(),
        "BlendIndices" => "BLENDINDICES0".to_owned(),
        "BlendWeights" => "BLENDWEIGHT0".to_owned(),
        "PuppetShadowData" => "TEXCOORD7".to_owned(),
        _ => return None,
    })
}

/// `source` has gone through the preprocessor, which also found `defines`. `inputs` is what the stage before passes on.
pub fn translate(
    stage: Stage,
    source: &str,
    combos: &[(String, i32)],
    defines: &HashMap<String, String>,
    inputs: &[Variable],
    geometry: bool,
) -> Result<Translated> {
    let mut translator = Translator {
        stage,
        defines,
        head: String::new(),
        body: String::new(),
        attributes: Vec::new(),
        varyings: Vec::new(),
    };
    let mut own_inputs = Vec::new();
    let statements = statements(source);
    let last_interface = statements.iter().rposition(|text| matches!(first_word(text), "in" | "out" | "varying"));
    for (index, text) in statements.iter().enumerate() {
        translator.statement(text, &mut own_inputs)?;
        if stage == Stage::Geometry && Some(index) == last_interface {
            // The functions of a geometry shader use the structures by name.
            write_structure(&mut translator.body, "VS_OUTPUT", inputs);
            write_structure(&mut translator.body, "PS_INPUT", &translator.varyings);
        }
    }
    let Translator { mut head, body, attributes, varyings, .. } = translator;
    head.push_str(&body);
    let body = head;

    let mut hlsl = String::with_capacity(PRELUDE.len() + body.len() + 1024);
    hlsl.push_str(PRELUDE);
    for (name, value) in combos {
        let _ = writeln!(hlsl, "#define {name} {value}");
    }
    match stage {
        Stage::Vertex => {
            hlsl.push_str("static float4 gl_Position;\nstatic uint gl_VertexID;\nstatic uint gl_InstanceID;\n");
            hlsl.push_str(&body);
            write_vertex_main(&mut hlsl, &attributes, &varyings, uses(&body, "gl_ViewportIndex"))?;
        }
        Stage::Geometry => hlsl.push_str(&body),
        Stage::Pixel => {
            hlsl.push_str("static float4 gl_FragColor;\nstatic float4 gl_FragCoord;\n");
            hlsl.push_str(&body);
            write_pixel_main(&mut hlsl, inputs, &varyings, geometry);
        }
    }
    Ok(Translated { hlsl, attributes, outputs: varyings })
}

struct Translator<'a> {
    stage: Stage,
    defines: &'a HashMap<String, String>,
    /// The declarations. They come first, because included files use textures that the shader declares after them.
    head: String,
    body: String,
    attributes: Vec<Variable>,
    varyings: Vec<Variable>,
}

impl Translator<'_> {
    fn statement(&mut self, text: &str, own_inputs: &mut Vec<Variable>) -> Result<()> {
        let word = first_word(text);
        match word {
            "" if text.starts_with('#') => self.line(text),
            "uniform" => self.uniform(text)?,
            "attribute" => self.interface(text, |this, variable| this.attributes.push(variable))?,
            "varying" => self.interface(text, |this, variable| this.varyings.push(variable))?,
            // Only geometry shaders have these.
            "in" => own_inputs.extend(self.variables(text)?),
            "out" => {
                let mut variables = self.variables(text)?;
                variables.retain(|variable| variable.name != "gl_Position");
                self.varyings.extend(variables);
            }
            // Without `static`, the compiler takes a constant for one that the program sets.
            "const" => self.line(&format!("static {text}")),
            "static" | "struct" | "cbuffer" | "precision" | "Texture2D" | "SamplerState" | "StructuredBuffer" => {
                if word != "precision" {
                    self.line(text);
                }
            }
            _ => match function_name(text) {
                Some("main") if self.stage == Stage::Geometry => {
                    let input = "point VS_OUTPUT IN[1], inout TriangleStream<PS_INPUT> OUT";
                    let start = text.find("main").expect("the name was found in this text");
                    let open = start + text[start..].find('(').expect("a function has brackets");
                    let close = open + text[open..].find(')').expect("a function has brackets");
                    self.line(&format!("{}{input}{}", &text[..=open], &text[close..]));
                }
                Some("main") => self.line(&text.replacen("main", "original_main", 1)),
                Some(name) => {
                    if REPLACEABLE.contains(&name) {
                        self.line(&format!("#undef {name}"));
                    }
                    self.line(text);
                }
                None => self.line(&format!("static {text}")),
            },
        }
        Ok(())
    }

    fn line(&mut self, text: &str) {
        self.body.push_str(text);
        self.body.push('\n');
    }

    fn uniform(&mut self, text: &str) -> Result<()> {
        for variable in self.variables(text)? {
            let name = &variable.name;
            let slot = register(name).map(|slot| (format!(" : register(t{slot})"), format!(" : register(s{slot})")));
            let (texture, sampler) = slot.unwrap_or_default();
            let text = match variable.kind.as_str() {
                "sampler2D" | "sampler2DBackBuffer" => {
                    format!("Texture2D {name}{texture};\nSamplerState {name}SamplerState{sampler};")
                }
                "sampler3D" => format!("Texture3D {name}{texture};\nSamplerState {name}SamplerState{sampler};"),
                "sampler2DComparison" => {
                    format!("Texture2D {name}{texture};\nSamplerComparisonState {name}SamplerComparisonState{sampler};")
                }
                // Values that the program sets are plain global variables in HLSL.
                _ => format!("{};", variable.declaration()),
            };
            let _ = writeln!(self.head, "{text}");
        }
        Ok(())
    }

    fn interface(&mut self, text: &str, mut keep: impl FnMut(&mut Self, Variable)) -> Result<()> {
        for variable in self.variables(text)? {
            if self.stage != Stage::Geometry {
                let _ = writeln!(self.head, "static {};", variable.declaration());
            }
            keep(self, variable);
        }
        Ok(())
    }

    /// Takes `varying vec4 v_Name[COUNT], v_Other;` apart.
    fn variables(&self, text: &str) -> Result<Vec<Variable>> {
        let text = text.trim_end_matches(|letter: char| letter == ';' || letter.is_whitespace());
        let text = text.split('=').next().unwrap_or_default();
        let mut words =
            text.split_whitespace().skip(1).filter(|word| !matches!(*word, "mediump" | "lowp" | "highp" | "const"));
        let kind = words.next().ok_or_else(|| format!("{text:?} has no type"))?.to_owned();
        let names = words.collect::<Vec<_>>().join(" ");
        let variables = names.split(',').map(|name| {
            let (name, count) = match name.split_once('[') {
                Some((name, count)) => {
                    let count = count.trim_end().trim_end_matches(']');
                    (name, Some(number(count, self.defines)?.clamp(1, 4096) as usize))
                }
                None => (name, None),
            };
            Ok(Variable { name: name.trim().to_owned(), kind: kind.clone(), count })
        });
        variables.collect()
    }
}

/// The slot for a texture. Those with a number keep it, and the ones that only the engine sets come after them.
pub fn register(name: &str) -> Option<usize> {
    let rest = name.strip_prefix("g_Texture")?;
    match rest {
        "ShadowAtlas" => Some(10),
        "ShadowAtlasRaw" => Some(11),
        "LightCookie" => Some(12),
        "SSAO" => Some(13),
        number => number.parse().ok().filter(|&slot| slot < 10),
    }
}

fn write_structure(output: &mut String, name: &str, variables: &[Variable]) {
    let _ = write!(output, "struct {name} {{\n\tfloat4 gl_Position : SV_POSITION;\n");
    let mut slot = 0;
    for variable in variables.iter().filter(|variable| variable.name != "gl_Position") {
        let whole = if variable.whole() { "nointerpolation " } else { "" };
        let _ = writeln!(output, "\t{whole}{} : TEXCOORD{slot};", variable.declaration());
        slot += variable.registers();
    }
    output.push_str("};\n");
}

fn write_vertex_main(
    output: &mut String,
    attributes: &[Variable],
    varyings: &[Variable],
    viewport: bool,
) -> Result<()> {
    write_structure(output, "VS_OUTPUT", varyings);
    output.push_str("struct VS_INPUT {\n");
    for attribute in attributes {
        let semantic = semantic(&attribute.name);
        let semantic = semantic.ok_or_else(|| format!("the shader reads {}, which is not known", attribute.name))?;
        let _ = writeln!(output, "\t{} : {semantic};", attribute.declaration());
    }
    output.push_str("\tuint gl_VertexID : SV_VertexID;\n\tuint gl_InstanceID : SV_InstanceID;\n};\n");
    let index = if viewport { ", out uint viewport : SV_ViewportArrayIndex" } else { "" };
    let _ = writeln!(output, "VS_OUTPUT main(VS_INPUT IN{index}) {{");
    output.push_str("\tgl_VertexID = IN.gl_VertexID;\n\tgl_InstanceID = IN.gl_InstanceID;\n");
    for Variable { name, .. } in attributes {
        let _ = writeln!(output, "\t{name} = IN.{name};");
    }
    output.push_str("\toriginal_main();\n\tVS_OUTPUT OUT = (VS_OUTPUT)0;\n");
    for Variable { name, .. } in varyings {
        let _ = writeln!(output, "\tOUT.{name} = {name};");
    }
    if viewport {
        output.push_str("\tviewport = gl_ViewportIndex;\n");
    }
    output.push_str("\tOUT.gl_Position = gl_Position;\n\treturn OUT;\n}\n");
    Ok(())
}

fn write_pixel_main(output: &mut String, inputs: &[Variable], varyings: &[Variable], geometry: bool) {
    // The structure has to be the same as the one of the stage before, also where that one names or orders things
    // differently. Otherwise the values arrive in the wrong places.
    let structure = if geometry { "PS_INPUT" } else { "VS_OUTPUT" };
    write_structure(output, structure, inputs);
    let _ = writeln!(output, "float4 main({structure} IN) : SV_TARGET {{\n\tgl_FragCoord = IN.gl_Position;");
    for variable in varyings {
        let name = &variable.name;
        let given = inputs.iter().find(|input| input.name == *name);
        let given = given.filter(|input| input.count == variable.count);
        let line = match given.map(|input| (input.width(), variable.width())) {
            Some((Some(given), Some(wanted))) if given < wanted => {
                let zeros = ", 0".repeat(wanted - given);
                format!("{name} = {}(IN.{name}{zeros});", variable.kind)
            }
            Some((Some(given), Some(wanted))) if given > wanted && variable.count.is_none() => {
                format!("{name} = IN.{name}.{};", &"xyzw"[..wanted])
            }
            Some(_) => format!("{name} = IN.{name};"),
            // The compiler refuses a value that is never set.
            None => {
                let count = variable.count.map(|count| format!("[{count}]")).unwrap_or_default();
                format!(
                    "{{ static const {} zero{count} = ({}{count})0; {name} = zero; }}",
                    variable.kind, variable.kind
                )
            }
        };
        let _ = writeln!(output, "\t{line}");
    }
    output.push_str("\toriginal_main();\n\treturn gl_FragColor;\n}\n");
}

fn first_word(text: &str) -> &str {
    let end = text.find(|letter: char| !letter.is_alphanumeric() && letter != '_').unwrap_or(text.len());
    &text[..end]
}

fn uses(text: &str, name: &str) -> bool {
    text.contains(name)
}

/// The name, if the text is a function with a body or without.
fn function_name(text: &str) -> Option<&str> {
    // Something like [maxvertexcount(4)] may stand in front.
    let text = if text.starts_with('[') { text.split_once(']')?.1 } else { text };
    let open = text.find('(')?;
    if text[..open].contains(['=', '{', '[']) {
        return None;
    }
    let mut words = text[..open].split_whitespace().rev();
    let name = words.next()?;
    // There has to be a type in front of the name.
    words.next().map(|_| name)
}

/// Splits a shader into declarations, functions and lines for the preprocessor.
fn statements(source: &str) -> Vec<&str> {
    let mut list = Vec::new();
    let bytes = source.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at].is_ascii_whitespace() || bytes[at] == b';' {
            at += 1;
            continue;
        }
        let start = at;
        if bytes[at] == b'#' {
            at = source[at..].find('\n').map_or(bytes.len(), |length| at + length);
            list.push(source[start..at].trim_end());
            continue;
        }
        let mut depth = 0_i32;
        let mut has_body = false;
        while at < bytes.len() {
            match bytes[at] {
                b'(' | b'[' | b'{' => {
                    has_body |= bytes[at] == b'{' && depth == 0;
                    depth += 1;
                }
                b')' | b']' | b'}' => {
                    depth -= 1;
                    // The end of a function. A structure or a list of values continues up to its semicolon.
                    let ends = depth <= 0 && bytes[at] == b'}' && has_body;
                    if ends && function_name(&source[start..at]).is_some() {
                        at += 1;
                        break;
                    }
                }
                b';' if depth <= 0 => {
                    at += 1;
                    break;
                }
                _ => {}
            }
            at += 1;
        }
        list.push(source[start..at].trim_end());
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    fn squeeze(text: &str) -> String {
        text.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn run(stage: Stage, source: &str, inputs: &[Variable]) -> Translated {
        let defines = HashMap::from([("N".to_owned(), "4".to_owned())]);
        translate(stage, source, &[], &defines, inputs, false).unwrap()
    }

    #[test]
    fn splits_a_shader() {
        let source = "#define A 1\nuniform float x;\nconst float list[2] = { 1.0, 2.0 };\nstruct S { int a; };\n\
            float f(float a) { if (a > 0.0) { return 1.0; } return 2.0; }\nvoid main() { f(x); }";
        let parts = statements(source);
        assert_eq!(parts.len(), 6);
        assert_eq!(parts[2], "const float list[2] = { 1.0, 2.0 };");
        assert_eq!(parts[3], "struct S { int a; };");
        assert!(parts[4].ends_with("return 2.0; }"));
        assert_eq!(function_name(parts[4]), Some("f"));
        assert_eq!(function_name("[maxvertexcount(4)]\nvoid main() {}"), Some("main"));
        assert_eq!(function_name("vec2 a = vec2(1.0, 2.0);"), None);
        assert_eq!(function_name("vec2 a[2] = { vec2(1.0, 2.0) };"), None);
    }

    #[test]
    fn passes_values_from_stage_to_stage() {
        let vertex = run(
            Stage::Vertex,
            "attribute vec3 a_Position; attribute vec2 a_TexCoordC2; varying vec4 v_A; varying vec2 v_B[N];
             void main() { gl_Position = vec4(a_Position, 1.0); }",
            &[],
        );
        let text = squeeze(&vertex.hlsl);
        assert!(text.contains("vec2 a_TexCoordC2 : TEXCOORD2;"), "{text}");
        assert!(text.contains("vec4 v_A : TEXCOORD0; vec2 v_B[4] : TEXCOORD1;"), "{text}");
        assert!(text.contains("void original_main() {"), "{text}");

        // The pixel shader declares them in another order and with other sizes.
        let source = "varying vec2 v_A; varying vec3 v_C; void main() { gl_FragColor = vec4(v_A, 0.0, 1.0); }";
        let text = squeeze(&run(Stage::Pixel, source, &vertex.outputs).hlsl);
        assert!(text.contains("vec4 v_A : TEXCOORD0; vec2 v_B[4] : TEXCOORD1;"), "{text}");
        assert!(text.contains("v_A = IN.v_A.xy;"), "{text}");
        assert!(text.contains("v_C = zero;"), "{text}");
    }

    #[test]
    fn turns_uniforms_and_globals_into_hlsl() {
        let source =
            "uniform sampler2D g_Texture3; uniform mat4x3 g_Bones[N]; const float PI = 3.14; float counter = 0.0;
            float mod(float a, float b) { return a; } void main() {}";
        let text = squeeze(&run(Stage::Pixel, source, &[]).hlsl);
        assert!(text.contains("Texture2D g_Texture3 : register(t3);"), "{text}");
        assert!(text.contains("SamplerState g_Texture3SamplerState : register(s3);"), "{text}");
        assert!(text.contains(" mat4x3 g_Bones[4];"), "{text}");
        assert!(text.contains("static const float PI = 3.14;"), "{text}");
        assert!(text.contains("static float counter = 0.0;"), "{text}");
        assert!(text.contains("#undef mod float mod(float a, float b)"), "{text}");
        // An included file may use a texture before the shader declares it.
        let source = "#define TWO 2.0\nvec4 f() { return g_Texture0.Load(0) * TWO; } uniform sampler2D g_Texture0; void main() {}";
        let text = run(Stage::Pixel, source, &[]).hlsl;
        assert!(text.find("Texture2D g_Texture0").unwrap() < text.find("vec4 f()").unwrap(), "{text}");
        assert!(text.contains("#define TWO 2.0"), "{text}");
    }

    #[test]
    fn knows_the_attributes() {
        assert_eq!(semantic("a_TexCoordVec4C1").as_deref(), Some("TEXCOORD1"));
        assert_eq!(semantic("a_TexCoordVec4").as_deref(), Some("TEXCOORD0"));
        assert_eq!(semantic("a_Color4u").as_deref(), Some("COLOR0"));
        assert_eq!(semantic("a_Other"), None);
    }
}
