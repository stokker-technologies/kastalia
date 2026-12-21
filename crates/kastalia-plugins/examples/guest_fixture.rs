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
use kastalia_plugin::{
    Dependency, GetSettingsRequest, Host, InvokeCommandResponse, Registration, Severity, ShowMessageRequest, graph, register,
};

#[cfg(target_arch = "wasm32")]
#[allow(unsafe_code, reason = "Harmos links the guest by this registration symbol")]
#[unsafe(no_mangle)]
pub fn harmos_register() -> Registration {
    register(
        "fixture",
        "1.0.0",
        |ctx| {
            ctx.register(Dependency::<ShowMessageRequest>::new())?;
            ctx.register(Dependency::<graph::GetBlockRequest>::new())?;
            ctx.register(Dependency::<GetSettingsRequest>::new())?;
            ctx.register(harmos::SettingsDeclarations {
                values: vec![harmos::SettingDeclaration {
                    name: "deck".into(),
                    title: "Deck".into(),
                    default: Some(harmos::SettingValue {
                        value: Some(harmos::setting_value::Value::Text("Default".into())),
                    }),
                    ..Default::default()
                }],
            })
        },
        async |ctx, request| {
            let text = if request.command == "read" {
                let block = request.block.unwrap_or_default();
                ctx.call(graph::GetBlockRequest { block }).await?.block.unwrap().content
            } else if request.command == "settings" {
                let settings = ctx.call(GetSettingsRequest {}).await?;
                let field = &settings.values[0];
                format!("{}:{}:{:?}", settings.schema, field.id, field.value)
            } else {
                request.block.unwrap_or_default()
            };
            ctx.call(ShowMessageRequest { severity: Severity::Info as i32, text }).await?;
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
