/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

//! Executable guest for the runtime integration test.

#[cfg(target_arch = "wasm32")]
use kastalia_plugin::{Dependency, GetSettingsRequest, Host, InvokeCommandResponse, Registration, Severity, ShowMessageRequest, register};

#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code, reason = "Harmos links the guest by this registration symbol")]
#[unsafe(no_mangle)]
pub fn harmos_register() -> Registration {
    register(
        "fixture",
        "1.0.0",
        |ctx| {
            ctx.register(Dependency::<ShowMessageRequest>::new())?;
            ctx.register(Dependency::<GetSettingsRequest>::new())
        },
        async |ctx, request| {
            if request.command == "settings" {
                ctx.call(GetSettingsRequest {}).await?;
            }
            ctx.call(ShowMessageRequest {
                severity: Severity::Info as i32,
                text: request.block.unwrap_or_default(),
            })
            .await?;
            // Signal that the command has reached the guest before consuming fuel.
            if request.command == "spin" {
                loop {
                    core::hint::spin_loop();
                }
            }
            Ok(InvokeCommandResponse {})
        },
    )
    .unwrap()
}
