/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// AnkiConnect Version Probe

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports

use kastalia_plugin::{
    Context, Dependency, Error, Host, HttpPostJsonRequest, InvokeCommandRequest, InvokeCommandResponse, Registration, Result, Severity,
    ShowMessageRequest, register,
};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/* === Enums === */

/* === Traits === */

/* === Implementations === */

/* === Public Functions === */

#[allow(unsafe_code, reason = "Harmos links the guest by this registration symbol")]
#[unsafe(no_mangle)]
pub fn harmos_register() -> Registration {
    register(
        "org_example_anki_probe",
        "0.1.0",
        |ctx| {
            ctx.register(Dependency::<HttpPostJsonRequest>::new())?;
            ctx.register(Dependency::<ShowMessageRequest>::new())
        },
        invoke,
    )
    .expect("valid probe declarations")
}

/* === Private Functions === */

async fn invoke(ctx: &Context, request: InvokeCommandRequest) -> Result<InvokeCommandResponse> {
    if request.command != "probe" {
        return Err(Error::Invalid("unknown command".into()));
    }
    probe(ctx).await?;
    Ok(InvokeCommandResponse {})
}

async fn probe(host: &(impl Host<HttpPostJsonRequest> + Host<ShowMessageRequest>)) -> Result<()> {
    let response = host
        .call(HttpPostJsonRequest {
            scheme: "http".into(),
            host: "127.0.0.1".into(),
            port: 8765,
            json: br#"{"action":"version","version":6}"#.to_vec(),
        })
        .await?;
    host.call(ShowMessageRequest {
        severity: if response.status == 200 { Severity::Info } else { Severity::Error } as i32,
        text: format!("AnkiConnect HTTP {}: {}", response.status, String::from_utf8_lossy(&response.json)),
    })
    .await?;
    Ok(())
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;
    use kastalia_plugin::{HttpPostJsonResponse, ShowMessageResponse};

    struct Mock;

    impl Host<HttpPostJsonRequest> for Mock {
        async fn call(&self, request: HttpPostJsonRequest) -> Result<HttpPostJsonResponse> {
            assert_eq!(request.scheme, "http");
            assert_eq!(request.host, "127.0.0.1");
            assert_eq!(request.port, 8765);
            assert_eq!(request.json, br#"{"action":"version","version":6}"#);
            Ok(HttpPostJsonResponse {
                status: 200,
                json: br#"{"result":6,"error":null}"#.to_vec(),
            })
        }
    }

    impl Host<ShowMessageRequest> for Mock {
        async fn call(&self, request: ShowMessageRequest) -> Result<ShowMessageResponse> {
            assert_eq!(request.severity(), Severity::Info);
            assert_eq!(request.text, r#"AnkiConnect HTTP 200: {"result":6,"error":null}"#);
            Ok(ShowMessageResponse {})
        }
    }

    #[test]
    fn registers_and_probes() {
        let metadata = harmos_register().metadata().unwrap();
        assert_eq!(metadata.id, "org_example_anki_probe");
        assert_eq!(metadata.requirements.len(), 2);
        let mut context = std::task::Context::from_waker(std::task::Waker::noop());
        assert!(matches!(std::pin::pin!(probe(&Mock)).poll(&mut context), std::task::Poll::Ready(Ok(()))));
    }
}
