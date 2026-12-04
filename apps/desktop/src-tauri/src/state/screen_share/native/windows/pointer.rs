//! The pointer drawn into a duplicated picture on the GPU (Desktop
//! Duplication leaves it out). Nothing is read back: the shape is uploaded
//! once per shape change and drawn as a textured quad with fixed-function
//! blending, as OBS draws its own pointer, so the capture never waits on a
//! GPU kept busy by another app.
//!
//! The three shapes Desktop Duplication hands out become one or two layers
//! (pure, [`layers`]):
//!
//! - **Color:** straight alpha, drawn with `src * a + dst * (1 - a)`.
//! - **Monochrome** and **masked color:** an AND layer, drawn with
//!   `dst * src`, then an XOR layer, drawn with
//!   `src * (1 - dst) + dst * (1 - src)`, which is the XOR of each channel
//!   where the layer is black or white (the pointers' colors). A masked-color
//!   pixel with alpha 0 replaces the picture (AND black, XOR its color); one
//!   with alpha 0xFF is XORed with it (AND white).

use windows::{
    Win32::Graphics::{
        Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST, Fxc::D3DCompile, ID3DBlob},
        Direct3D11::{
            D3D11_BIND_SHADER_RESOURCE, D3D11_BLEND, D3D11_BLEND_DESC, D3D11_BLEND_INV_DEST_COLOR,
            D3D11_BLEND_INV_SRC_ALPHA, D3D11_BLEND_INV_SRC_COLOR, D3D11_BLEND_ONE,
            D3D11_BLEND_OP_ADD, D3D11_BLEND_SRC_ALPHA, D3D11_BLEND_SRC_COLOR, D3D11_BLEND_ZERO,
            D3D11_COLOR_WRITE_ENABLE_BLUE, D3D11_COLOR_WRITE_ENABLE_GREEN,
            D3D11_COLOR_WRITE_ENABLE_RED, D3D11_FILTER_MIN_MAG_MIP_POINT,
            D3D11_RENDER_TARGET_BLEND_DESC, D3D11_SAMPLER_DESC, D3D11_SUBRESOURCE_DATA,
            D3D11_TEXTURE_ADDRESS_CLAMP, D3D11_TEXTURE2D_DESC, D3D11_USAGE_IMMUTABLE,
            D3D11_VIEWPORT, ID3D11BlendState, ID3D11PixelShader, ID3D11RenderTargetView,
            ID3D11SamplerState, ID3D11ShaderResourceView, ID3D11Texture2D, ID3D11VertexShader,
        },
        Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
    },
    core::{Interface, PCSTR, Result, s},
};

use super::gpu::Gpu;
use super::select::Rect;

/// Desktop Duplication's shape types (`DXGI_OUTDUPL_POINTER_SHAPE_TYPE`).
const MONOCHROME: u32 = 1;
const COLOR: u32 = 2;

/// A pointer shape as Desktop Duplication hands it: its type, its size in
/// pixels (a monochrome one's height counts both masks), its row pitch and
/// its bits.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Shape<'a> {
    pub(crate) kind: u32,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) pitch: u32,
    pub(crate) bits: &'a [u8],
}

/// A shape as BGRA layers of `width` x `height`, rows packed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Layers {
    Alpha {
        width: u32,
        height: u32,
        pixels: Vec<u8>,
    },
    Masked {
        width: u32,
        height: u32,
        and: Vec<u8>,
        xor: Vec<u8>,
    },
}

impl Layers {
    /// The pointer's size on the screen.
    pub(crate) const fn size(&self) -> (u32, u32) {
        match self {
            Self::Alpha { width, height, .. } | Self::Masked { width, height, .. } => {
                (*width, *height)
            }
        }
    }
}

/// The layers of `shape` (see the module doc); `None` for an empty one.
pub(crate) fn layers(shape: Shape<'_>) -> Option<Layers> {
    let width = shape.width as usize;
    let height = if shape.kind == MONOCHROME {
        shape.height as usize / 2
    } else {
        shape.height as usize
    };
    if width == 0 || height == 0 {
        return None;
    }
    let pitch = shape.pitch as usize;
    let byte = |at: usize| shape.bits.get(at).copied().unwrap_or(0);
    let mut first = vec![0_u8; width * height * 4];
    let mut second = vec![0_u8; width * height * 4];
    for row in 0..height {
        for column in 0..width {
            let at = (row * width + column) * 4;
            match shape.kind {
                MONOCHROME => {
                    let mask = 0x80_u8 >> (column % 8);
                    let and = byte(row * pitch + column / 8) & mask != 0;
                    let xor = byte((row + height) * pitch + column / 8) & mask != 0;
                    let (and, xor) = (if and { 0xFF } else { 0 }, if xor { 0xFF } else { 0 });
                    first[at..at + 4].copy_from_slice(&[and, and, and, 0xFF]);
                    second[at..at + 4].copy_from_slice(&[xor, xor, xor, 0xFF]);
                }
                COLOR => {
                    let source = row * pitch + column * 4;
                    for channel in 0..4 {
                        first[at + channel] = byte(source + channel);
                    }
                }
                _ => {
                    let source = row * pitch + column * 4;
                    let keep = if byte(source + 3) == 0 { 0 } else { 0xFF };
                    first[at..at + 4].copy_from_slice(&[keep, keep, keep, 0xFF]);
                    for channel in 0..3 {
                        second[at + channel] = byte(source + channel);
                    }
                    second[at + 3] = 0xFF;
                }
            }
        }
    }
    let (width, height) = (width as u32, height as u32);
    Some(if shape.kind == COLOR {
        Layers::Alpha {
            width,
            height,
            pixels: first,
        }
    } else {
        Layers::Masked {
            width,
            height,
            and: first,
            xor: second,
        }
    })
}

/// A fullscreen triangle over the viewport (the pointer's rectangle), and
/// the shape sampled at its pixels.
const SHADER: &str = r"
Texture2D shape : register(t0);
SamplerState nearest : register(s0);
struct Vertex { float4 position : SV_Position; float2 uv : TEXCOORD0; };
Vertex vs(uint id : SV_VertexID) {
    Vertex output;
    output.uv = float2((id << 1) & 2, id & 2);
    output.position = float4(output.uv * float2(2, -2) + float2(-1, 1), 0, 1);
    return output;
}
float4 ps(Vertex input) : SV_Target { return shape.Sample(nearest, input.uv); }
";

fn compile(entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    let mut code: Option<ID3DBlob> = None;
    // SAFETY: compiles a constant source of the length passed; the blob is
    // read only while held.
    unsafe {
        D3DCompile(
            SHADER.as_ptr().cast(),
            SHADER.len(),
            s!("pointer"),
            None,
            None,
            entry,
            target,
            0,
            0,
            &mut code,
            None,
        )?;
        let code = code.ok_or_else(windows::core::Error::empty)?;
        Ok(
            std::slice::from_raw_parts(code.GetBufferPointer().cast::<u8>(), code.GetBufferSize())
                .to_vec(),
        )
    }
}

/// One blend of a layer into the picture, colors only (the picture's alpha
/// stays).
fn blend(gpu: &Gpu, source: D3D11_BLEND, destination: D3D11_BLEND) -> Result<ID3D11BlendState> {
    let mut desc = D3D11_BLEND_DESC::default();
    desc.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
        BlendEnable: true.into(),
        SrcBlend: source,
        DestBlend: destination,
        BlendOp: D3D11_BLEND_OP_ADD,
        SrcBlendAlpha: D3D11_BLEND_ZERO,
        DestBlendAlpha: D3D11_BLEND_ONE,
        BlendOpAlpha: D3D11_BLEND_OP_ADD,
        RenderTargetWriteMask: (D3D11_COLOR_WRITE_ENABLE_RED.0
            | D3D11_COLOR_WRITE_ENABLE_GREEN.0
            | D3D11_COLOR_WRITE_ENABLE_BLUE.0) as u8,
    };
    let mut state = None;
    // SAFETY: a blend description and an out-pointer to a local.
    unsafe { gpu.device.CreateBlendState(&desc, Some(&mut state))? };
    state.ok_or_else(windows::core::Error::empty)
}

/// One layer on the GPU.
struct Layer {
    _texture: ID3D11Texture2D,
    view: ID3D11ShaderResourceView,
}

fn layer(gpu: &Gpu, width: u32, height: u32, pixels: &[u8]) -> Result<Layer> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_IMMUTABLE,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        ..Default::default()
    };
    let data = D3D11_SUBRESOURCE_DATA {
        pSysMem: pixels.as_ptr().cast(),
        SysMemPitch: width * 4,
        SysMemSlicePitch: 0,
    };
    let mut texture = None;
    let mut view = None;
    // SAFETY: an immutable texture made from `pixels`, which hold
    // `width * height` BGRA pixels; out-pointers to locals.
    unsafe {
        gpu.device
            .CreateTexture2D(&desc, Some(&data), Some(&mut texture))?;
        let texture = texture.ok_or_else(windows::core::Error::empty)?;
        gpu.device
            .CreateShaderResourceView(&texture, None, Some(&mut view))?;
        Ok(Layer {
            _texture: texture,
            view: view.ok_or_else(windows::core::Error::empty)?,
        })
    }
}

/// Draws the pointer into pictures on one device.
pub(crate) struct PointerPainter {
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    over: ID3D11BlendState,
    and: ID3D11BlendState,
    xor: ID3D11BlendState,
    /// The shape's layers, for the shape numbered `.0`.
    shape: Option<(u64, (u32, u32), Vec<Layer>)>,
    /// The render target view of the picture drawn into last.
    target: Option<(ID3D11Texture2D, ID3D11RenderTargetView)>,
}

impl PointerPainter {
    pub(crate) fn new(gpu: &Gpu) -> Result<Self> {
        let vertex_code = compile(s!("vs"), s!("vs_4_0"))?;
        let pixel_code = compile(s!("ps"), s!("ps_4_0"))?;
        let (mut vertex, mut pixel, mut sampler) = (None, None, None);
        let sampler_desc = D3D11_SAMPLER_DESC {
            Filter: D3D11_FILTER_MIN_MAG_MIP_POINT,
            AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
            AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
            MaxLOD: f32::MAX,
            ..Default::default()
        };
        // SAFETY: shader and sampler creation from compiled code and a
        // description; out-pointers to locals.
        unsafe {
            gpu.device
                .CreateVertexShader(&vertex_code, None, Some(&mut vertex))?;
            gpu.device
                .CreatePixelShader(&pixel_code, None, Some(&mut pixel))?;
            gpu.device
                .CreateSamplerState(&sampler_desc, Some(&mut sampler))?;
        }
        Ok(Self {
            vertex: vertex.ok_or_else(windows::core::Error::empty)?,
            pixel: pixel.ok_or_else(windows::core::Error::empty)?,
            sampler: sampler.ok_or_else(windows::core::Error::empty)?,
            over: blend(gpu, D3D11_BLEND_SRC_ALPHA, D3D11_BLEND_INV_SRC_ALPHA)?,
            and: blend(gpu, D3D11_BLEND_ZERO, D3D11_BLEND_SRC_COLOR)?,
            xor: blend(gpu, D3D11_BLEND_INV_DEST_COLOR, D3D11_BLEND_INV_SRC_COLOR)?,
            shape: None,
            target: None,
        })
    }

    /// Draws shape number `serial` (`shape`, read only when it changed) into
    /// `picture` with its top-left at `at` (picture pixels); a pointer partly
    /// outside the picture is cut by the viewport.
    pub(crate) fn draw(
        &mut self,
        gpu: &Gpu,
        picture: &ID3D11Texture2D,
        at: (i32, i32),
        serial: u64,
        shape: Shape<'_>,
    ) -> Result<()> {
        if self.shape.as_ref().map(|(kept, ..)| *kept) != Some(serial) {
            self.shape = None;
            let Some(layers) = layers(shape) else {
                return Ok(());
            };
            let (width, height) = layers.size();
            let made = match &layers {
                Layers::Alpha { pixels, .. } => vec![layer(gpu, width, height, pixels)?],
                Layers::Masked { and, xor, .. } => vec![
                    layer(gpu, width, height, and)?,
                    layer(gpu, width, height, xor)?,
                ],
            };
            self.shape = Some((serial, (width, height), made));
        }
        if self
            .target
            .as_ref()
            .is_none_or(|(kept, _)| kept.as_raw() != picture.as_raw())
        {
            let mut view = None;
            // SAFETY: a render target view of a picture texture of this device.
            unsafe {
                gpu.device
                    .CreateRenderTargetView(picture, None, Some(&mut view))?;
            }
            self.target = Some((
                picture.clone(),
                view.ok_or_else(windows::core::Error::empty)?,
            ));
        }
        let (Some((_, (width, height), made)), Some((_, view))) =
            (self.shape.as_ref(), self.target.as_ref())
        else {
            return Ok(());
        };
        let viewport = D3D11_VIEWPORT {
            TopLeftX: at.0 as f32,
            TopLeftY: at.1 as f32,
            Width: *width as f32,
            Height: *height as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let passes: Vec<(&ID3D11BlendState, &Layer)> = match made.as_slice() {
            [alpha] => vec![(&self.over, alpha)],
            [and, xor] => vec![(&self.and, and), (&self.xor, xor)],
            _ => Vec::new(),
        };
        let context = &gpu.context;
        // SAFETY: pipeline state of this device's context, all objects live;
        // three vertices from the vertex id, no buffers.
        unsafe {
            context.IASetInputLayout(None);
            context.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            context.VSSetShader(&self.vertex, None);
            context.PSSetShader(&self.pixel, None);
            context.PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            context.RSSetViewports(Some(&[viewport]));
            context.OMSetRenderTargets(Some(&[Some(view.clone())]), None);
            for (state, layer) in passes {
                context.OMSetBlendState(state, None, u32::MAX);
                context.PSSetShaderResources(0, Some(&[Some(layer.view.clone())]));
                context.Draw(3, 0);
            }
            context.PSSetShaderResources(0, Some(&[None]));
            context.OMSetRenderTargets(None, None);
        }
        Ok(())
    }
}

/// `pointer`'s place in a picture, if any of it shows there.
pub(crate) fn shows_in(pointer: Rect, picture: (u32, u32)) -> bool {
    !pointer
        .clamped(Rect::new(0, 0, picture.0 as i32, picture.1 as i32))
        .is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Composes `layers` into one BGRA `pixel` the way the GPU's blends do.
    fn compose(layers: &Layers, index: usize, pixel: [u8; 3]) -> [u8; 3] {
        let at = index * 4;
        let mut out = [0_u8; 3];
        for channel in 0..3 {
            let destination = f64::from(pixel[channel]) / 255.0;
            let value = match layers {
                Layers::Alpha { pixels, .. } => {
                    let alpha = f64::from(pixels[at + 3]) / 255.0;
                    f64::from(pixels[at + channel]) / 255.0 * alpha + destination * (1.0 - alpha)
                }
                Layers::Masked { and, xor, .. } => {
                    let kept = destination * f64::from(and[at + channel]) / 255.0;
                    let source = f64::from(xor[at + channel]) / 255.0;
                    source * (1.0 - kept) + kept * (1.0 - source)
                }
            };
            out[channel] = (value * 255.0).round() as u8;
        }
        out
    }

    #[test]
    fn a_color_pointer_blends_by_its_alpha() {
        let bits = [255, 0, 0, 255, 255, 0, 0, 0];
        let shape = Shape {
            kind: COLOR,
            width: 2,
            height: 1,
            pitch: 8,
            bits: &bits,
        };
        let layers = layers(shape).unwrap();
        assert_eq!(layers.size(), (2, 1));
        assert_eq!(compose(&layers, 0, [100, 100, 100]), [255, 0, 0]);
        assert_eq!(compose(&layers, 1, [100, 100, 100]), [100, 100, 100]);
    }

    #[test]
    fn a_monochrome_pointer_ands_then_xors() {
        // One row of 8 pixels: AND mask row, then XOR mask row.
        // Pixel 0: AND 0, XOR 0 -> black. Pixel 1: AND 1, XOR 0 -> kept.
        // Pixel 2: AND 1, XOR 1 -> inverted. Pixel 3: AND 0, XOR 1 -> white.
        let bits = [0b0110_0000, 0b0011_0000];
        let shape = Shape {
            kind: MONOCHROME,
            width: 8,
            height: 2,
            pitch: 1,
            bits: &bits,
        };
        let layers = layers(shape).unwrap();
        assert_eq!(layers.size(), (8, 1));
        assert_eq!(compose(&layers, 0, [50, 50, 50]), [0, 0, 0]);
        assert_eq!(compose(&layers, 1, [50, 50, 50]), [50, 50, 50]);
        assert_eq!(compose(&layers, 2, [50, 50, 50]), [205, 205, 205]);
        assert_eq!(compose(&layers, 3, [50, 50, 50]), [255, 255, 255]);
    }

    #[test]
    fn a_masked_color_pointer_replaces_at_alpha_zero_and_inverts_with_white() {
        // Pixel 0 replaces with red; pixel 1 XORs with white (inverts).
        let bits = [0, 0, 255, 0, 255, 255, 255, 255];
        let shape = Shape {
            kind: 4,
            width: 2,
            height: 1,
            pitch: 8,
            bits: &bits,
        };
        let layers = layers(shape).unwrap();
        assert_eq!(compose(&layers, 0, [100, 100, 100]), [0, 0, 255]);
        assert_eq!(compose(&layers, 1, [100, 150, 200]), [155, 105, 55]);
    }

    #[test]
    fn an_empty_shape_draws_nothing_and_an_off_picture_pointer_does_not_show() {
        let shape = Shape {
            kind: COLOR,
            width: 0,
            height: 0,
            pitch: 0,
            bits: &[],
        };
        assert!(layers(shape).is_none());
        assert!(shows_in(Rect::new(-5, -5, 5, 5), (100, 100)));
        assert!(!shows_in(Rect::new(100, 0, 132, 32), (100, 100)));
    }
}
