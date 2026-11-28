// SPDX-License-Identifier: MIT OR Apache-2.0
//! Runs VSL compute shaders on a Vulkan device.
//!
//! This is the independent check on [`tpt_vectis_shader`]'s output. A real driver compiles the
//! SPIR-V, so a module the driver rejects fails here, and the results can be compared with the
//! CPU reference interpreter.
//!
//! The crate uses `unsafe` for the Vulkan FFI, which is why it allows `unsafe_code` for itself.
//! Everything else in the workspace still denies it.
//!
//! Requirements: a Vulkan loader and a device with a compute queue. Tests that need a device are
//! `#[ignore]`, so a machine without one still passes `cargo test`. Run them with
//! `cargo test -p tpt-vectis-gpu -- --ignored`.

#![allow(unsafe_code)]

use std::ffi::CStr;
use std::fmt;

use ash::vk;
use tpt_vectis_shader::{compile, parse, Data};

/// Why a GPU run failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GpuError {
    /// The Vulkan loader could not be found or loaded.
    #[error("Vulkan loader not available: {0}")]
    Loader(String),
    /// No device with a compute queue was found.
    #[error("no Vulkan device with a compute queue was found")]
    NoComputeDevice,
    /// A Vulkan call failed.
    #[error("Vulkan call {call} failed: {code}")]
    Vulkan {
        /// Which call failed.
        call: &'static str,
        /// The Vulkan result code.
        code: String,
    },
    /// The shader did not compile.
    #[error("shader: {0}")]
    Shader(String),
    /// The invocation count is not a multiple of the workgroup size.
    #[error("{invocations} invocations is not a multiple of the workgroup size {workgroup}")]
    Dispatch {
        /// Requested invocations.
        invocations: u32,
        /// Workgroup size of the shader.
        workgroup: u32,
    },
    /// The program declares no buffers, which the runner needs.
    #[error("the shader declares no buffers")]
    NoBuffers,
    /// The buffers passed in do not match the shader's declarations.
    #[error("buffers do not match the shader: {0}")]
    BufferMismatch(String),
}

fn vk_err(call: &'static str) -> impl Fn(vk::Result) -> GpuError {
    move |r| GpuError::Vulkan {
        call,
        code: format!("{r:?}"),
    }
}

/// An open Vulkan device with a compute queue.
pub struct Gpu {
    entry: ash::Entry,
    instance: ash::Instance,
    device: ash::Device,
    queue: vk::Queue,
    queue_family: u32,
    memory: vk::PhysicalDeviceMemoryProperties,
    name: String,
}

impl fmt::Debug for Gpu {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Gpu").field("name", &self.name).finish()
    }
}

impl Gpu {
    /// Open the best available device. Discrete GPUs are preferred over integrated ones.
    pub fn open() -> Result<Gpu, GpuError> {
        let entry = unsafe { ash::Entry::load() }.map_err(|e| GpuError::Loader(e.to_string()))?;
        let app = vk::ApplicationInfo::default()
            .application_name(c"tpt-vectis")
            .api_version(vk::make_api_version(0, 1, 1, 0));
        let create = vk::InstanceCreateInfo::default().application_info(&app);
        let instance =
            unsafe { entry.create_instance(&create, None) }.map_err(vk_err("vkCreateInstance"))?;

        // VECTIS_GPU selects a device by a substring of its name, for example `Intel`.
        let filter = std::env::var("VECTIS_GPU").ok();
        let chosen = match pick_device(&instance, filter.as_deref()) {
            Ok(c) => c,
            Err(e) => {
                unsafe { instance.destroy_instance(None) };
                return Err(e);
            }
        };
        let (phys, family, name, memory) = chosen;

        let priorities = [1.0f32];
        let queue_info = vk::DeviceQueueCreateInfo::default()
            .queue_family_index(family)
            .queue_priorities(&priorities);
        let device_info =
            vk::DeviceCreateInfo::default().queue_create_infos(std::slice::from_ref(&queue_info));
        let device = match unsafe { instance.create_device(phys, &device_info, None) } {
            Ok(d) => d,
            Err(e) => {
                unsafe { instance.destroy_instance(None) };
                return Err(vk_err("vkCreateDevice")(e));
            }
        };
        let queue = unsafe { device.get_device_queue(family, 0) };
        Ok(Gpu {
            entry,
            instance,
            device,
            queue,
            queue_family: family,
            memory,
            name,
        })
    }

    /// The device's name, for example `NVIDIA GeForce RTX 3050`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Compile VSL source, run it once per invocation on the device, and update `buffers`.
    /// `invocations` must be a multiple of the shader's workgroup size.
    pub fn run_vsl(
        &self,
        source: &str,
        buffers: &mut [Data],
        invocations: u32,
    ) -> Result<(), GpuError> {
        let program = parse(source).map_err(|e| GpuError::Shader(e.to_string()))?;
        let spirv = compile(source).map_err(|e| GpuError::Shader(e.to_string()))?;
        self.run_spirv(&spirv, program.workgroup, buffers, invocations)
    }

    /// Run already-compiled SPIR-V. `workgroup` must match the module's local size.
    pub fn run_spirv(
        &self,
        spirv: &[u32],
        workgroup: u32,
        buffers: &mut [Data],
        invocations: u32,
    ) -> Result<(), GpuError> {
        if buffers.is_empty() {
            return Err(GpuError::NoBuffers);
        }
        if workgroup == 0 || invocations % workgroup != 0 {
            return Err(GpuError::Dispatch {
                invocations,
                workgroup,
            });
        }
        let mut res = Resources::new(&self.device);
        let result = self.execute(&mut res, spirv, workgroup, buffers, invocations);
        // Resources are released by `res`'s Drop, on success and failure alike.
        result
    }

    fn execute(
        &self,
        res: &mut Resources<'_>,
        spirv: &[u32],
        workgroup: u32,
        buffers: &mut [Data],
        invocations: u32,
    ) -> Result<(), GpuError> {
        let d = &self.device;
        let n = buffers.len() as u32;

        // Storage buffers, host-visible so the data can be written and read directly.
        for buf in buffers.iter() {
            let bytes = (buf.len().max(1) * 4) as u64;
            let info = vk::BufferCreateInfo::default()
                .size(bytes)
                .usage(vk::BufferUsageFlags::STORAGE_BUFFER)
                .sharing_mode(vk::SharingMode::EXCLUSIVE);
            let buffer =
                unsafe { d.create_buffer(&info, None) }.map_err(vk_err("vkCreateBuffer"))?;
            res.buffers.push((buffer, vk::DeviceMemory::null(), bytes));
            let reqs = unsafe { d.get_buffer_memory_requirements(buffer) };
            let type_index = self.memory_type(
                reqs.memory_type_bits,
                vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
            )?;
            let alloc = vk::MemoryAllocateInfo::default()
                .allocation_size(reqs.size)
                .memory_type_index(type_index);
            let memory =
                unsafe { d.allocate_memory(&alloc, None) }.map_err(vk_err("vkAllocateMemory"))?;
            res.buffers.last_mut().expect("just pushed").1 = memory;
            unsafe { d.bind_buffer_memory(buffer, memory, 0) }
                .map_err(vk_err("vkBindBufferMemory"))?;
        }
        for (i, buf) in buffers.iter().enumerate() {
            let (_, memory, bytes) = res.buffers[i];
            write_mapped(d, memory, bytes, buf)?;
        }

        let module_info = vk::ShaderModuleCreateInfo::default().code(spirv);
        let module = unsafe { d.create_shader_module(&module_info, None) }
            .map_err(vk_err("vkCreateShaderModule"))?;
        res.shader = Some(module);

        let bindings: Vec<vk::DescriptorSetLayoutBinding> = (0..n)
            .map(|i| {
                vk::DescriptorSetLayoutBinding::default()
                    .binding(i)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .descriptor_count(1)
                    .stage_flags(vk::ShaderStageFlags::COMPUTE)
            })
            .collect();
        let set_layout_info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings);
        let set_layout = unsafe { d.create_descriptor_set_layout(&set_layout_info, None) }
            .map_err(vk_err("vkCreateDescriptorSetLayout"))?;
        res.set_layout = Some(set_layout);

        let layouts = [set_layout];
        let layout_info = vk::PipelineLayoutCreateInfo::default().set_layouts(&layouts);
        let pipeline_layout = unsafe { d.create_pipeline_layout(&layout_info, None) }
            .map_err(vk_err("vkCreatePipelineLayout"))?;
        res.pipeline_layout = Some(pipeline_layout);

        let stage = vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::COMPUTE)
            .module(module)
            .name(c"main");
        let pipeline_info = vk::ComputePipelineCreateInfo::default()
            .stage(stage)
            .layout(pipeline_layout);
        let pipeline = match unsafe {
            d.create_compute_pipelines(vk::PipelineCache::null(), &[pipeline_info], None)
        } {
            Ok(p) => p[0],
            Err((_, e)) => return Err(vk_err("vkCreateComputePipelines")(e)),
        };
        res.pipeline = Some(pipeline);

        let pool_sizes = [vk::DescriptorPoolSize::default()
            .ty(vk::DescriptorType::STORAGE_BUFFER)
            .descriptor_count(n)];
        let pool_info = vk::DescriptorPoolCreateInfo::default()
            .max_sets(1)
            .pool_sizes(&pool_sizes);
        let pool = unsafe { d.create_descriptor_pool(&pool_info, None) }
            .map_err(vk_err("vkCreateDescriptorPool"))?;
        res.pool = Some(pool);
        let alloc = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(pool)
            .set_layouts(&layouts);
        let set = unsafe { d.allocate_descriptor_sets(&alloc) }
            .map_err(vk_err("vkAllocateDescriptorSets"))?[0];

        let infos: Vec<vk::DescriptorBufferInfo> = res
            .buffers
            .iter()
            .map(|(b, _, _)| {
                vk::DescriptorBufferInfo::default()
                    .buffer(*b)
                    .offset(0)
                    .range(vk::WHOLE_SIZE)
            })
            .collect();
        let writes: Vec<vk::WriteDescriptorSet> = infos
            .iter()
            .enumerate()
            .map(|(i, info)| {
                vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(i as u32)
                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                    .buffer_info(std::slice::from_ref(info))
            })
            .collect();
        unsafe { d.update_descriptor_sets(&writes, &[]) };

        let cmd_pool_info =
            vk::CommandPoolCreateInfo::default().queue_family_index(self.queue_family);
        let cmd_pool = unsafe { d.create_command_pool(&cmd_pool_info, None) }
            .map_err(vk_err("vkCreateCommandPool"))?;
        res.cmd_pool = Some(cmd_pool);
        let cb_alloc = vk::CommandBufferAllocateInfo::default()
            .command_pool(cmd_pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        let cb = unsafe { d.allocate_command_buffers(&cb_alloc) }
            .map_err(vk_err("vkAllocateCommandBuffers"))?[0];

        let begin = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        unsafe {
            d.begin_command_buffer(cb, &begin)
                .map_err(vk_err("vkBeginCommandBuffer"))?;
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::COMPUTE, pipeline);
            d.cmd_bind_descriptor_sets(
                cb,
                vk::PipelineBindPoint::COMPUTE,
                pipeline_layout,
                0,
                &[set],
                &[],
            );
            d.cmd_dispatch(cb, invocations / workgroup, 1, 1);
            d.end_command_buffer(cb)
                .map_err(vk_err("vkEndCommandBuffer"))?;
        }

        let fence = unsafe { d.create_fence(&vk::FenceCreateInfo::default(), None) }
            .map_err(vk_err("vkCreateFence"))?;
        res.fence = Some(fence);
        let cbs = [cb];
        let submit = vk::SubmitInfo::default().command_buffers(&cbs);
        unsafe {
            d.queue_submit(self.queue, &[submit], fence)
                .map_err(vk_err("vkQueueSubmit"))?;
            d.wait_for_fences(&[fence], true, u64::MAX)
                .map_err(vk_err("vkWaitForFences"))?;
        }

        for (i, buf) in buffers.iter_mut().enumerate() {
            let (_, memory, bytes) = res.buffers[i];
            read_mapped(d, memory, bytes, buf)?;
        }
        Ok(())
    }

    fn memory_type(&self, type_bits: u32, want: vk::MemoryPropertyFlags) -> Result<u32, GpuError> {
        (0..self.memory.memory_type_count)
            .find(|i| {
                type_bits & (1 << i) != 0
                    && self.memory.memory_types[*i as usize]
                        .property_flags
                        .contains(want)
            })
            .ok_or_else(|| GpuError::Vulkan {
                call: "memory type selection",
                code: "no host-visible memory type".into(),
            })
    }
}

impl Drop for Gpu {
    fn drop(&mut self) {
        unsafe {
            let _ = self.device.device_wait_idle();
            self.device.destroy_device(None);
            self.instance.destroy_instance(None);
        }
        let _ = &self.entry;
    }
}

/// Pick the physical device: a compute-capable device, discrete before integrated. With
/// `filter`, only devices whose name contains it (case-insensitively) are considered.
fn pick_device(
    instance: &ash::Instance,
    filter: Option<&str>,
) -> Result<
    (
        vk::PhysicalDevice,
        u32,
        String,
        vk::PhysicalDeviceMemoryProperties,
    ),
    GpuError,
> {
    let devices = unsafe { instance.enumerate_physical_devices() }
        .map_err(vk_err("vkEnumeratePhysicalDevices"))?;
    let mut best: Option<(
        i32,
        (
            vk::PhysicalDevice,
            u32,
            String,
            vk::PhysicalDeviceMemoryProperties,
        ),
    )> = None;
    for pd in devices {
        let families = unsafe { instance.get_physical_device_queue_family_properties(pd) };
        let Some(family) = families
            .iter()
            .position(|f| f.queue_flags.contains(vk::QueueFlags::COMPUTE))
        else {
            continue;
        };
        let props = unsafe { instance.get_physical_device_properties(pd) };
        let name = unsafe { CStr::from_ptr(props.device_name.as_ptr()) }
            .to_string_lossy()
            .into_owned();
        if let Some(f) = filter {
            if !name.to_lowercase().contains(&f.to_lowercase()) {
                continue;
            }
        }
        let score = match props.device_type {
            vk::PhysicalDeviceType::DISCRETE_GPU => 3,
            vk::PhysicalDeviceType::INTEGRATED_GPU => 2,
            vk::PhysicalDeviceType::VIRTUAL_GPU => 1,
            _ => 0,
        };
        let memory = unsafe { instance.get_physical_device_memory_properties(pd) };
        if best.as_ref().is_none_or(|(s, _)| score > *s) {
            best = Some((score, (pd, family as u32, name, memory)));
        }
    }
    best.map(|(_, c)| c).ok_or(GpuError::NoComputeDevice)
}

fn write_mapped(
    d: &ash::Device,
    memory: vk::DeviceMemory,
    bytes: u64,
    data: &Data,
) -> Result<(), GpuError> {
    unsafe {
        let ptr = d
            .map_memory(memory, 0, bytes, vk::MemoryMapFlags::empty())
            .map_err(vk_err("vkMapMemory"))? as *mut u32;
        match data {
            Data::F32(v) => {
                for (i, x) in v.iter().enumerate() {
                    *ptr.add(i) = x.to_bits();
                }
            }
            Data::U32(v) => {
                for (i, x) in v.iter().enumerate() {
                    *ptr.add(i) = *x;
                }
            }
        }
        d.unmap_memory(memory);
    }
    Ok(())
}

fn read_mapped(
    d: &ash::Device,
    memory: vk::DeviceMemory,
    bytes: u64,
    data: &mut Data,
) -> Result<(), GpuError> {
    unsafe {
        let ptr = d
            .map_memory(memory, 0, bytes, vk::MemoryMapFlags::empty())
            .map_err(vk_err("vkMapMemory"))? as *const u32;
        match data {
            Data::F32(v) => {
                for (i, x) in v.iter_mut().enumerate() {
                    *x = f32::from_bits(*ptr.add(i));
                }
            }
            Data::U32(v) => {
                for (i, x) in v.iter_mut().enumerate() {
                    *x = *ptr.add(i);
                }
            }
        }
        d.unmap_memory(memory);
    }
    Ok(())
}

/// Vulkan objects created for one run. Destroyed in reverse order when dropped, so a failure
/// part-way through leaks nothing.
struct Resources<'d> {
    device: &'d ash::Device,
    buffers: Vec<(vk::Buffer, vk::DeviceMemory, u64)>,
    shader: Option<vk::ShaderModule>,
    set_layout: Option<vk::DescriptorSetLayout>,
    pipeline_layout: Option<vk::PipelineLayout>,
    pipeline: Option<vk::Pipeline>,
    pool: Option<vk::DescriptorPool>,
    cmd_pool: Option<vk::CommandPool>,
    fence: Option<vk::Fence>,
}

impl<'d> Resources<'d> {
    fn new(device: &'d ash::Device) -> Self {
        Self {
            device,
            buffers: Vec::new(),
            shader: None,
            set_layout: None,
            pipeline_layout: None,
            pipeline: None,
            pool: None,
            cmd_pool: None,
            fence: None,
        }
    }
}

impl Drop for Resources<'_> {
    fn drop(&mut self) {
        let d = self.device;
        unsafe {
            if let Some(f) = self.fence.take() {
                d.destroy_fence(f, None);
            }
            if let Some(p) = self.cmd_pool.take() {
                d.destroy_command_pool(p, None);
            }
            if let Some(p) = self.pool.take() {
                d.destroy_descriptor_pool(p, None);
            }
            if let Some(p) = self.pipeline.take() {
                d.destroy_pipeline(p, None);
            }
            if let Some(l) = self.pipeline_layout.take() {
                d.destroy_pipeline_layout(l, None);
            }
            if let Some(l) = self.set_layout.take() {
                d.destroy_descriptor_set_layout(l, None);
            }
            if let Some(m) = self.shader.take() {
                d.destroy_shader_module(m, None);
            }
            for (buffer, memory, _) in self.buffers.drain(..) {
                if buffer != vk::Buffer::null() {
                    d.destroy_buffer(buffer, None);
                }
                if memory != vk::DeviceMemory::null() {
                    d.free_memory(memory, None);
                }
            }
        }
    }
}
