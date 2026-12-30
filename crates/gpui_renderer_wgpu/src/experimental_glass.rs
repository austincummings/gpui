use crate::wgpu_renderer::DEPTH_FORMAT;
use anyhow::{Context as _, Result};
use bytemuck::{Pod, Zeroable};
use gpui::{
    Bounds, DevicePixels, ExperimentalGlass, GlassDebug, GlassFusion, GlassMaterial, ScaledPixels,
    Size,
};
use smallvec::SmallVec;
use std::num::NonZeroU64;

const SHADER: &str = include_str!("experimental_glass.wgsl");

#[repr(C, align(16))]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GlassParams {
    center: [f32; 2],
    half_size: [f32; 2],
    radii: [f32; 4],
    clip_min: [f32; 2],
    clip_max: [f32; 2],
    scale_factor: f32,
    opacity: f32,
    depth: f32,
    frost: f32,
    refraction: f32,
    dispersion: f32,
    specular: f32,
    rim: f32,
    tint: [f32; 4],
    contact: [f32; 2],
    light_direction: [f32; 2],
    highlight: f32,
    pressure: f32,
    highlight_radius: f32,
    debug_mode: u32,
    companions: [[f32; 4]; 3],
    companion_radii: [f32; 3],
    fusion_distance: f32,
    companion_optics: [[f32; 4]; 3],
    companion_contacts: [[f32; 4]; 3],
}

impl From<&ExperimentalGlass> for GlassParams {
    fn from(glass: &ExperimentalGlass) -> Self {
        let ExperimentalGlass {
            bounds,
            corner_radii,
            ref fusion,
            content_mask,
            opacity,
            scale_factor,
            material,
            contact,
            highlight,
            pressure,
            quad_count: _,
        } = *glass;
        let GlassMaterial {
            depth,
            frost,
            refraction,
            dispersion,
            specular,
            rim,
            tint,
            fallback: _,
            interaction,
        } = material;
        // Clipping must not move the optical center or create a new bevel.
        let clip = if fusion.is_some() {
            content_mask.bounds
        } else {
            bounds.intersect(&content_mask.bounds)
        };
        let GlassFusion {
            distance,
            companions,
        } = fusion.as_deref().copied().unwrap_or_default();
        let center = bounds.center();
        let half_size = [bounds.size.width.0 * 0.5, bounds.size.height.0 * 0.5];
        let settings = interaction.unwrap_or_default();
        let (sin, cos) = settings.light_rotation.to_radians().sin_cos();
        // Compress the effective bevel, not the requested depth: on small
        // buttons the latter is often much larger than the available space.
        let thickness = |size: Size<ScaledPixels>, depth: gpui::Pixels, pressure: f32| {
            let max = 0.28 * size.width.0.min(size.height.0);
            let depth = depth.scale(scale_factor).0.min(max);
            let compression = settings.press_depth.scale(scale_factor).0.min(depth * 0.8);
            (depth - compression * pressure).clamp(0., max)
        };
        Self {
            center: [center.x.0, center.y.0],
            half_size,
            radii: [
                corner_radii.top_left.0,
                corner_radii.top_right.0,
                corner_radii.bottom_right.0,
                corner_radii.bottom_left.0,
            ],
            clip_min: [clip.left().0, clip.top().0],
            clip_max: [clip.right().0, clip.bottom().0],
            scale_factor,
            opacity: opacity.clamp(0.0, 1.0),
            depth: thickness(bounds.size, depth, pressure),
            frost: frost.scale(scale_factor).0,
            refraction,
            dispersion,
            specular,
            rim,
            tint: tint.map_or([0.0; 4], |color| {
                let color = color.to_rgb();
                [color.r, color.g, color.b, 0.35 * color.a.clamp(0.0, 1.0)]
            }),
            contact: [contact.x.0, contact.y.0],
            light_direction: [-0.48 * cos + 0.88 * sin, -0.48 * sin - 0.88 * cos],
            highlight,
            pressure,
            highlight_radius: (half_size[0].min(half_size[1]) * 1.7)
                .clamp(40. * scale_factor, 112. * scale_factor),
            debug_mode: match settings.debug {
                GlassDebug::Off => 0,
                GlassDebug::Normals => 1,
                GlassDebug::Displacement => 2,
            },
            companions: companions.map(|member| {
                let center = member.bounds.center();
                let size = member.bounds.size;
                [
                    center.x.0,
                    center.y.0,
                    size.width.0 * 0.5,
                    size.height.0 * 0.5,
                ]
            }),
            companion_radii: companions.map(|member| member.radius.0),
            fusion_distance: distance.0,
            companion_optics: companions.map(|member| {
                [
                    thickness(member.bounds.size, member.depth, member.pressure),
                    member.frost.scale(scale_factor).0,
                    member.refraction,
                    member.specular,
                ]
            }),
            companion_contacts: companions.map(|member| {
                [
                    member.contact.x.0,
                    member.contact.y.0,
                    member.highlight,
                    member.pressure,
                ]
            }),
        }
    }
}

struct Backdrop {
    view: wgpu::TextureView,
    binding: wgpu::BindGroup,
}

/// Accumulate GPUI paint in `backdrop`. For each intermediate lens, copy
/// only its sampling footprint to `snapshot` before drawing back into the
/// same accumulation target. Only the final lens transfers the whole frame.
pub(super) struct GlassPass {
    optics_pipeline: wgpu::RenderPipeline,
    transfer_pipeline: wgpu::RenderPipeline,
    params: wgpu::Buffer,
    params_binding: wgpu::BindGroup,
    stride: u32,
    backdrop: Backdrop,
    snapshot: Option<Backdrop>,
    lenses: Vec<Lens>,
}

struct Lens {
    regions: SmallVec<[Bounds<ScaledPixels>; 4]>,
    margin: f32,
}

impl Lens {
    fn new(lens: &ExperimentalGlass, params: &GlassParams) -> Self {
        let mut regions = SmallVec::new();
        // Avoid turning a diagonal chain into a large bounding rectangle.
        // A small repeated strip is safe: each draw replaces pixels from
        // the same immutable snapshot, never blends a second coat.
        for mut region in lens.visible_regions() {
            let area = |r: &Bounds<ScaledPixels>| r.size.width.0 * r.size.height.0;
            while let Some(i) = regions.iter().position(|r| {
                region.intersects(r) && area(&region.union(r)) <= area(&region) + area(r)
            }) {
                region = region.union(&regions.swap_remove(i));
            }
            regions.push(region);
        }
        // At grazing incidence the refracted ray moves < 1.1 depths.
        // Crown (<= depth/3) and dispersion (<= 20%) still fit within
        // two depths. Include frost taps and the bilinear footprint.
        // The three terms blend independently at a bridge. A maximum of
        // the per-member displacement products would underestimate it.
        let mut depth = params.depth;
        let mut refraction = params.refraction;
        let mut frost = params.frost;
        for [d, f, r, _] in params.companion_optics {
            depth = depth.max(d);
            frost = frost.max(f);
            refraction = refraction.max(r);
        }
        Self {
            regions,
            margin: 2.0 * (depth * refraction + frost) + 1.0,
        }
    }
}

pub(super) struct GlassDraw<'a> {
    pass: &'a GlassPass,
    offset: u32,
    target: LensTarget<'a>,
    scissors: SmallVec<[ScreenRect; 4]>,
}

enum LensTarget<'a> {
    Backdrop { snapshot: &'a Backdrop },
    Frame,
}

impl GlassPass {
    pub(super) fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        size: Size<DevicePixels>,
        texture_layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
    ) -> Self {
        let params_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("glass_params"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: NonZeroU64::new(size_of::<GlassParams>() as u64),
                },
                count: None,
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("experimental_glass"),
            bind_group_layouts: &[Some(&params_layout), Some(texture_layout)],
            immediate_size: 0,
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("experimental_glass"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let create_pipeline = |label: &str, fragment: &str| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_glass"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    targets: &[Some(format.into())],
                    compilation_options: Default::default(),
                }),
                primitive: Default::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(false),
                    depth_compare: Some(wgpu::CompareFunction::Always),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                multiview_mask: None,
                cache: None,
            })
        };
        let optics_pipeline = create_pipeline("experimental_glass", "fs_glass");
        let transfer_pipeline = create_pipeline("glass_transfer", "fs_transfer");
        let stride = (size_of::<GlassParams>() as u32)
            .next_multiple_of(device.limits().min_uniform_buffer_offset_alignment);
        let (params, params_binding) = create_params(device, &optics_pipeline, stride.into());
        let backdrop = create_backdrop(device, format, size, &optics_pipeline, sampler);
        Self {
            optics_pipeline,
            transfer_pipeline,
            params,
            params_binding,
            stride,
            backdrop,
            snapshot: None,
            lenses: Vec::new(),
        }
    }

    pub(super) fn prepare(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        sampler: &wgpu::Sampler,
        size: Size<DevicePixels>,
        lenses: &[ExperimentalGlass],
    ) -> Result<()> {
        let texture = self.backdrop.view.texture();
        let format = texture.format();
        if texture.width() != size.width.0 as u32 || texture.height() != size.height.0 as u32 {
            self.backdrop = create_backdrop(device, format, size, &self.optics_pipeline, sampler);
            self.snapshot = None;
        }
        if lenses.len() > 1 && self.snapshot.is_none() {
            self.snapshot = Some(create_backdrop(
                device,
                format,
                size,
                &self.optics_pipeline,
                sampler,
            ));
        }

        // Queue writes run before the entire submission, not between draws.
        // Give every lens a distinct, dynamically aligned slice in one upload.
        let bytes = u32::try_from(lenses.len())?
            .checked_mul(self.stride)
            .context("too many glass lenses")?;
        let bytes = NonZeroU64::new(bytes.into()).context("empty glass pass")?;
        if bytes.get() > self.params.size() {
            let limit = device.limits().max_buffer_size;
            anyhow::ensure!(bytes.get() <= limit, "glass uniforms exceed buffer limit");
            (self.params, self.params_binding) = create_params(
                device,
                &self.optics_pipeline,
                bytes.get().next_power_of_two().min(limit),
            );
        }
        let mut upload = queue
            .write_buffer_with(&self.params, 0, bytes)
            .context("allocating glass uniforms")?;
        self.lenses.clear();
        for (index, lens) in lenses.iter().enumerate() {
            let params = GlassParams::from(lens);
            let start = index * self.stride as usize;
            upload
                .slice(start..start + size_of::<GlassParams>())
                .copy_from_slice(bytemuck::bytes_of(&params));
            self.lenses.push(Lens::new(lens, &params));
        }
        Ok(())
    }

    pub(super) fn backdrop(&self) -> &wgpu::TextureView {
        &self.backdrop.view
    }

    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn snapshot(&self) -> Option<&wgpu::Texture> {
        self.snapshot
            .as_ref()
            .map(|snapshot| snapshot.view.texture())
    }

    pub(super) fn begin_lens<'a>(
        &'a self,
        encoder: &mut wgpu::CommandEncoder,
        index: usize,
        frame: &'a wgpu::TextureView,
    ) -> (&'a wgpu::TextureView, GlassDraw<'a>) {
        let lens = &self.lenses[index];
        let texture = self.backdrop.view.texture();
        let mut draw = GlassDraw {
            pass: self,
            offset: index as u32 * self.stride,
            target: LensTarget::Frame,
            scissors: lens
                .regions
                .iter()
                .map(|rect| ScreenRect::new(rect, texture, 0.))
                .filter(|rect| !rect.is_empty())
                .collect(),
        };
        if index + 1 == self.lenses.len() {
            return (frame, draw);
        }

        let snapshot = self
            .snapshot
            .as_ref()
            .expect("multiple lenses require a snapshot");
        for region in &lens.regions {
            let capture = ScreenRect::new(region, texture, lens.margin);
            if capture.is_empty() {
                continue;
            }
            let origin = wgpu::Origin3d {
                x: capture.x,
                y: capture.y,
                z: 0,
            };
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    origin,
                    ..texture.as_image_copy()
                },
                wgpu::TexelCopyTextureInfo {
                    origin,
                    ..snapshot.view.texture().as_image_copy()
                },
                wgpu::Extent3d {
                    width: capture.width,
                    height: capture.height,
                    depth_or_array_layers: 1,
                },
            );
        }
        draw.target = LensTarget::Backdrop { snapshot };
        (&self.backdrop.view, draw)
    }
}

struct ScreenRect {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

impl ScreenRect {
    fn new(region: &Bounds<ScaledPixels>, texture: &wgpu::Texture, margin: f32) -> Self {
        let x = (region.left().0 - margin).floor() as u32;
        let y = (region.top().0 - margin).floor() as u32;
        let right = (region.right().0 + margin).ceil() as u32;
        let bottom = (region.bottom().0 + margin).ceil() as u32;
        Self {
            x,
            y,
            width: right.min(texture.width()).saturating_sub(x),
            height: bottom.min(texture.height()).saturating_sub(y),
        }
    }

    fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }
}

impl GlassDraw<'_> {
    #[cfg(all(test, target_os = "linux"))]
    pub(super) fn optics_rect(&self) -> (u32, u32, u32, u32) {
        let rect = &self.scissors[0];
        (rect.x, rect.y, rect.width, rect.height)
    }

    pub(super) fn load_op(&self) -> wgpu::LoadOp<wgpu::Color> {
        match self.target {
            LensTarget::Backdrop { .. } => wgpu::LoadOp::Load,
            LensTarget::Frame => wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
        }
    }

    pub(super) fn draw(self, pass: &mut wgpu::RenderPass<'_>) {
        let texture = self.pass.backdrop.view.texture();
        let covers_frame = self
            .scissors
            .first()
            .is_some_and(|rect| rect.width == texture.width() && rect.height == texture.height());
        pass.set_bind_group(0, &self.pass.params_binding, &[self.offset]);
        match self.target {
            LensTarget::Backdrop { snapshot } => pass.set_bind_group(1, &snapshot.binding, &[]),
            LensTarget::Frame => {
                pass.set_bind_group(1, &self.pass.backdrop.binding, &[]);
                // The surface is render-only. Seed it with the whole backdrop
                // even if the final lens is offscreen. A full-frame optics
                // draw already writes every pixel, including rounded corners.
                if !covers_frame {
                    pass.set_pipeline(&self.pass.transfer_pipeline);
                    pass.draw(0..3, 0..1);
                }
            }
        }
        if self.scissors.is_empty() {
            return;
        }
        pass.set_pipeline(&self.pass.optics_pipeline);
        for rect in &self.scissors {
            if !covers_frame {
                pass.set_scissor_rect(rect.x, rect.y, rect.width, rect.height);
            }
            pass.draw(0..3, 0..1);
        }
        if !covers_frame {
            pass.set_scissor_rect(0, 0, texture.width(), texture.height());
        }
    }
}

fn create_params(
    device: &wgpu::Device,
    pipeline: &wgpu::RenderPipeline,
    size: u64,
) -> (wgpu::Buffer, wgpu::BindGroup) {
    let params = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("glass_params"),
        size,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let binding = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("glass_params"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &params,
                offset: 0,
                size: NonZeroU64::new(size_of::<GlassParams>() as u64),
            }),
        }],
    });
    (params, binding)
}

fn create_backdrop(
    device: &wgpu::Device,
    format: wgpu::TextureFormat,
    size: Size<DevicePixels>,
    pipeline: &wgpu::RenderPipeline,
    sampler: &wgpu::Sampler,
) -> Backdrop {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("glass_backdrop"),
        size: wgpu::Extent3d {
            width: size.width.0 as u32,
            height: size.height.0 as u32,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let binding = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("glass_backdrop"),
        layout: &pipeline.get_bind_group_layout(1),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    Backdrop { view, binding }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::offset_of;

    #[test]
    fn diagonal_glass_members_do_not_expand_to_a_window_sized_draw() {
        use gpui::{ContentMask, Corners, GlassMember, point, size};
        let bounds = |x| {
            Bounds::new(
                point(ScaledPixels(x), ScaledPixels(x)),
                size(ScaledPixels(20.), ScaledPixels(20.)),
            )
        };
        for spacing in [80., 140.] {
            let lens = ExperimentalGlass {
                bounds: bounds(40.),
                content_mask: ContentMask {
                    bounds: bounds(40.).dilate(ScaledPixels(600.)),
                },
                corner_radii: Corners::default(),
                scale_factor: 1.,
                opacity: 1.,
                material: GlassMaterial::default(),
                contact: Default::default(),
                highlight: 0.,
                pressure: 0.,
                quad_count: 0,
                fusion: Some(std::rc::Rc::new(GlassFusion {
                    distance: ScaledPixels(64.),
                    companions: [1., 2., 3.].map(|i| GlassMember {
                        bounds: bounds(40. + i * spacing),
                        ..Default::default()
                    }),
                })),
            };
            let prepared = Lens::new(&lens, &GlassParams::from(&lens));
            assert_eq!(prepared.regions.len(), 4);
            assert!(prepared.regions.iter().all(|r| r.size.width.0 <= 86.));
        }
    }

    #[test]
    fn glass_shader_is_valid_and_matches_uniform_layout() {
        let module = naga::front::wgsl::parse_str(SHADER).expect("glass shader should parse");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::empty(),
        )
        .validate(&module)
        .expect("glass shader should validate");

        let (_, uniform) = module
            .global_variables
            .iter()
            .find(|(_, var)| var.space == naga::AddressSpace::Uniform)
            .expect("glass uniform");
        let naga::TypeInner::Struct { members, span } = &module.types[uniform.ty].inner else {
            panic!("glass uniform should be a struct");
        };
        assert_eq!(*span as usize, size_of::<GlassParams>());
        let layout = members
            .iter()
            .map(|field| (field.name.as_deref().unwrap(), field.offset as usize))
            .collect::<Vec<_>>();
        assert_eq!(
            layout,
            [
                ("center", offset_of!(GlassParams, center)),
                ("half_size", offset_of!(GlassParams, half_size)),
                ("radii", offset_of!(GlassParams, radii)),
                ("clip_min", offset_of!(GlassParams, clip_min)),
                ("clip_max", offset_of!(GlassParams, clip_max)),
                ("scale_factor", offset_of!(GlassParams, scale_factor)),
                ("opacity", offset_of!(GlassParams, opacity)),
                ("depth", offset_of!(GlassParams, depth)),
                ("frost", offset_of!(GlassParams, frost)),
                ("refraction", offset_of!(GlassParams, refraction)),
                ("dispersion", offset_of!(GlassParams, dispersion)),
                ("specular", offset_of!(GlassParams, specular)),
                ("rim", offset_of!(GlassParams, rim)),
                ("tint", offset_of!(GlassParams, tint)),
                ("contact", offset_of!(GlassParams, contact)),
                ("light_direction", offset_of!(GlassParams, light_direction)),
                ("highlight", offset_of!(GlassParams, highlight)),
                ("pressure", offset_of!(GlassParams, pressure)),
                (
                    "highlight_radius",
                    offset_of!(GlassParams, highlight_radius)
                ),
                ("debug_mode", offset_of!(GlassParams, debug_mode)),
                ("companions", offset_of!(GlassParams, companions)),
                ("companion_radii", offset_of!(GlassParams, companion_radii)),
                ("fusion_distance", offset_of!(GlassParams, fusion_distance)),
                (
                    "companion_optics",
                    offset_of!(GlassParams, companion_optics)
                ),
                (
                    "companion_contacts",
                    offset_of!(GlassParams, companion_contacts)
                ),
            ]
        );
    }
}
