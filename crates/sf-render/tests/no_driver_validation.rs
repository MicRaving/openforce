// SPDX-License-Identifier: GPL-3.0-or-later
//! The tests create GPU devices on many threads at once, and the Vulkan validation layer of
//! SDK 1.4.357 dies in the allocator it bundles while a thread makes its first Vulkan call
//! (`sf_render::gpu::set_driver_validation`, `docs/TESTING.md`). As in the editor's test binary,
//! the layer is turned off once, before the test harness starts any thread; wgpu's own validation
//! stays on.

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
