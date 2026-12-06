// SPDX-License-Identifier: GPL-3.0-or-later
//! The GPU tests create their devices on many harness threads at once, and the Vulkan validation
//! layer of SDK 1.4.357 (`wgpu` asks for it in a debug build) dies in the allocator it bundles:
//! `0xC0000005` at `VkLayer_khronos_validation.dll+0xab64ad`, a null thread heap, which ended the
//! whole test binary now and then. As in the `sf-render` and editor test binaries
//! (`sf_render::gpu::set_driver_validation`), the layer is turned off once, before the harness
//! starts any thread, so it holds for every test file of this binary without a call in each;
//! `wgpu`'s own validation stays on.

#[cfg(windows)]
mod constructor {
    extern "C" fn off() {
        sf_render::gpu::set_driver_validation(false);
    }

    #[used]
    #[link_section = ".CRT$XCU"]
    static OFF: extern "C" fn() = off;
}

#[test]
fn the_layer_is_off_before_the_first_test() {
    #[cfg(windows)]
    assert!(!sf_render::gpu::driver_validation());
}
