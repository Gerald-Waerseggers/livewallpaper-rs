//! Compiles HLSL and keeps the results on disk.
//!
//! The compiler is `d3dcompiler_47.dll`, which is part of Windows. It takes much longer than anything else about
//! loading a scene, so what it returns is kept in a folder and used again the next time. The library is only loaded
//! when a shader is not in there yet.

use super::translate::Stage;
use crate::Result;
use serde::{Deserialize, Serialize};
use std::ffi::{CStr, CString, c_void};
use std::fs;
use std::path::PathBuf;
use std::sync::OnceLock;
use windows::Win32::Graphics::Direct3D::{D3D_SVT_FLOAT, ID3DBlob};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_SHADER_BUFFER_DESC, D3D11_SHADER_DESC, D3D11_SHADER_INPUT_BIND_DESC, D3D11_SHADER_TYPE_DESC,
    D3D11_SHADER_VARIABLE_DESC, ID3D11ShaderReflection,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{GUID, HRESULT, Interface, PCSTR, s, w};

/// A compiled shader, and what it has to be given.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Compiled {
    #[serde(skip)]
    pub code: Vec<u8>,
    pub constants: Vec<Constant>,
    /// The bytes that all constants take together.
    pub size: usize,
    /// The textures and other buffers that the shader reads, by slot.
    pub textures: Vec<(usize, String)>,
}

/// A value that the program sets.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Constant {
    pub name: String,
    pub offset: usize,
    pub size: usize,
    pub columns: usize,
    pub rows: usize,
    /// The number of elements of an array, and otherwise zero.
    pub elements: usize,
    /// Whether the value is a whole number instead of one with a decimal point.
    pub whole: bool,
}

/// Increase this when the same HLSL should give another result than before.
const VERSION: u32 = 2;

/// Compiles `hlsl`, or takes the result from an earlier time out of `folder`.
pub fn compile(hlsl: &str, stage: Stage, folder: Option<&PathBuf>) -> Result<Compiled> {
    let path = folder.map(|folder| folder.join(format!("{:032x}.shader", fingerprint(hlsl, stage))));
    if let Some(shader) = path.as_ref().and_then(|path| fs::read(path).ok()).and_then(|file| unpack(&file)) {
        return Ok(shader);
    }
    let shader = Compiler::get()?.compile(hlsl, stage)?;
    if let Some(path) = path {
        // Not being able to keep it only costs time.
        let _ = fs::create_dir_all(path.parent().expect("the path was joined from a folder"));
        let _ = fs::write(path, pack(&shader));
    }
    Ok(shader)
}

/// The size of the description, the description, and then the code.
fn pack(shader: &Compiled) -> Vec<u8> {
    let description = serde_json::to_vec(shader).expect("the description has no map with odd keys");
    let mut file = (description.len() as u32).to_le_bytes().to_vec();
    file.extend(description);
    file.extend(&shader.code);
    file
}

fn unpack(file: &[u8]) -> Option<Compiled> {
    let (size, rest) = file.split_first_chunk::<4>()?;
    let (description, code) = rest.split_at_checked(u32::from_le_bytes(*size) as usize)?;
    let mut shader: Compiled = serde_json::from_slice(description).ok()?;
    // Each compiled shader starts with this mark. A file that was not written completely may not.
    if !code.starts_with(b"DXBC") || code.get(24..28)? != (code.len() as u32).to_le_bytes() {
        return None;
    }
    shader.code = code.to_vec();
    Some(shader)
}

/// FNV-1a with 128 bits. The hash of the standard library may change from one version of Rust to the next.
fn fingerprint(hlsl: &str, stage: Stage) -> u128 {
    let parts = [stage.profile().as_bytes(), &VERSION.to_le_bytes(), hlsl.as_bytes()];
    parts.concat().iter().fold(0x6c62272e07bb014262b821756295c58d, |hash, &byte| {
        (hash ^ u128::from(byte)).wrapping_mul(0x0000000001000000000000000000013b)
    })
}

type D3DCompile = unsafe extern "system" fn(
    *const c_void,
    usize,
    PCSTR,
    *const c_void,
    *const c_void,
    PCSTR,
    PCSTR,
    u32,
    u32,
    *mut Option<ID3DBlob>,
    *mut Option<ID3DBlob>,
) -> HRESULT;
type D3DReflect = unsafe extern "system" fn(*const c_void, usize, *const GUID, *mut *mut c_void) -> HRESULT;

struct Compiler {
    compile: D3DCompile,
    reflect: D3DReflect,
}

impl Compiler {
    fn get() -> Result<&'static Self> {
        static COMPILER: OnceLock<Result<Compiler>> = OnceLock::new();
        COMPILER.get_or_init(Self::load).as_ref().map_err(String::clone)
    }

    fn load() -> Result<Self> {
        let library = unsafe { LoadLibraryExW(w!("d3dcompiler_47.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
            .map_err(|error| format!("the shader compiler of Windows cannot be loaded: {error}"))?;
        let function =
            |name| unsafe { GetProcAddress(library, name) }.ok_or("the shader compiler of Windows misses a function");
        // The signatures are those in d3dcompiler.h.
        unsafe {
            Ok(Self {
                compile: std::mem::transmute::<unsafe extern "system" fn() -> isize, D3DCompile>(function(s!(
                    "D3DCompile"
                ))?),
                reflect: std::mem::transmute::<unsafe extern "system" fn() -> isize, D3DReflect>(function(s!(
                    "D3DReflect"
                ))?),
            })
        }
    }

    fn compile(&self, hlsl: &str, stage: Stage) -> Result<Compiled> {
        /// D3DCOMPILE_OPTIMIZATION_LEVEL3
        const FLAGS: u32 = 1 << 15;
        let profile = CString::new(stage.profile()).expect("the profiles have no zero in them");
        let (mut code, mut messages) = (None, None);
        let result = unsafe {
            (self.compile)(
                hlsl.as_ptr().cast(),
                hlsl.len(),
                PCSTR::null(),
                std::ptr::null(),
                std::ptr::null(),
                s!("main"),
                PCSTR(profile.as_ptr().cast()),
                FLAGS,
                0,
                &mut code,
                &mut messages,
            )
        };
        let code = match (result.ok(), code) {
            (Ok(()), Some(code)) => bytes(&code),
            _ => {
                let messages = messages.map(|messages| String::from_utf8_lossy(&bytes(&messages)).into_owned());
                // The first errors are the useful ones, and warnings say nothing about why it failed.
                let messages = messages.unwrap_or_else(|| result.message());
                let errors: Vec<_> = messages.lines().filter(|line| line.contains("error")).take(3).collect();
                return Err(if errors.is_empty() { messages } else { errors.join("; ") });
            }
        };
        self.describe(code).map_err(|error| format!("the compiled shader cannot be read: {error}"))
    }

    fn describe(&self, code: Vec<u8>) -> windows::core::Result<Compiled> {
        let mut reflection = std::ptr::null_mut();
        let id = &ID3D11ShaderReflection::IID;
        unsafe { (self.reflect)(code.as_ptr().cast(), code.len(), id, &mut reflection) }.ok()?;
        let reflection = unsafe { ID3D11ShaderReflection::from_raw(reflection) };
        let mut description = D3D11_SHADER_DESC::default();
        unsafe { reflection.GetDesc(&mut description) }?;

        let mut shader = Compiled { code, constants: Vec::new(), size: 0, textures: Vec::new() };
        for index in 0..description.BoundResources {
            let mut resource = D3D11_SHADER_INPUT_BIND_DESC::default();
            unsafe { reflection.GetResourceBindingDesc(index, &mut resource) }?;
            // 0 is a buffer with constants and 3 a sampler. The others are textures and buffers.
            if !matches!(resource.Type.0, 0 | 3) {
                shader.textures.push((resource.BindPoint as usize, text(resource.Name)));
            }
        }
        if description.ConstantBuffers == 0 {
            return Ok(shader);
        }
        // All constants are plain global variables, so there is one buffer for them.
        let Some(buffer) = (unsafe { reflection.GetConstantBufferByName(s!("$Globals")) }) else { return Ok(shader) };
        let mut layout = D3D11_SHADER_BUFFER_DESC::default();
        if unsafe { buffer.GetDesc(&mut layout) }.is_err() {
            return Ok(shader);
        }
        shader.size = layout.Size as usize;
        for index in 0..layout.Variables {
            let Some(variable) = (unsafe { buffer.GetVariableByIndex(index) }) else { continue };
            let mut place = D3D11_SHADER_VARIABLE_DESC::default();
            unsafe { variable.GetDesc(&mut place) }?;
            /// D3D_SVF_USED
            const USED: u32 = 2;
            if place.uFlags & USED == 0 {
                continue;
            }
            let mut kind = D3D11_SHADER_TYPE_DESC::default();
            if let Some(description) = unsafe { variable.GetType() } {
                unsafe { description.GetDesc(&mut kind) }?;
            }
            shader.constants.push(Constant {
                name: text(place.Name),
                offset: place.StartOffset as usize,
                size: place.Size as usize,
                columns: kind.Columns as usize,
                rows: kind.Rows as usize,
                elements: kind.Elements as usize,
                whole: kind.Type != D3D_SVT_FLOAT,
            });
        }
        Ok(shader)
    }
}

fn bytes(blob: &ID3DBlob) -> Vec<u8> {
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize()) }.to_vec()
}

fn text(name: PCSTR) -> String {
    if name.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(name.0.cast()) }.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIXEL: &str = "float g_Time; float4x4 g_Matrix; float g_Unused; float3 g_List[2];
        Texture2D g_Texture1 : register(t1); SamplerState s : register(s1);
        float4 main(float4 p : SV_POSITION) : SV_TARGET {
            return mul(g_Texture1.Sample(s, p.xy), g_Matrix) * g_Time + g_List[1].xyzz;
        }";

    #[test]
    fn describes_what_a_shader_needs() {
        let shader = compile(PIXEL, Stage::Pixel, None).unwrap();
        assert_eq!(shader.textures, [(1, "g_Texture1".to_owned())]);
        let names: Vec<_> = shader.constants.iter().map(|constant| constant.name.as_str()).collect();
        assert_eq!(names, ["g_Time", "g_Matrix", "g_List"]);
        assert_eq!((shader.constants[1].rows, shader.constants[1].columns, shader.constants[1].offset), (4, 4, 16));
        assert_eq!(shader.constants[2].elements, 2);
        assert!(shader.size >= shader.constants[2].offset + shader.constants[2].size);
    }

    #[test]
    fn survives_being_packed() {
        let shader = compile(PIXEL, Stage::Pixel, None).unwrap();
        let file = pack(&shader);
        let copy = unpack(&file).unwrap();
        assert_eq!((copy.code, copy.constants, copy.size), (shader.code, shader.constants, shader.size));
        assert!(unpack(&file[..file.len() - 1]).is_none());
        assert!(unpack(&[]).is_none());
    }

    #[test]
    fn reports_errors() {
        let error = compile("float4 main() : SV_TARGET { return missing; }", Stage::Pixel, None).unwrap_err();
        assert!(error.contains("undeclared identifier 'missing'"), "{error}");
    }
}
