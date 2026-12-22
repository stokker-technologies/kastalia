/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// `kastalia-serve`, the old name of `kastalia serve`.

/* === Private Functions === */

fn main() -> std::process::ExitCode {
    kastalia_cli::forward("serve")
}
