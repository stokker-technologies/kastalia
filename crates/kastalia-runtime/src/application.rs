/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// The Harmos application: the graph is its managed state and every edit is a cataloged transaction.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports
use std::convert::Infallible;

// Third Party Imports
use harmos_runtime::{Application, Lifecycle, Setup, Startup};

// Local Imports
use kastalia_domain::{Edit, Graph, catalog};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

pub type Runtime = harmos_runtime::Runtime<Kastalia>;
pub type StateManager = harmos_runtime::state::StateManager<Kastalia>;

/* === Structs === */

pub struct Kastalia;

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Lifecycle for Kastalia {
    type Config = ();
    type Error = Infallible;
    type Context = Startup<Self>;

    async fn prepare((): (), setup: &mut Setup<Self>) -> Result<Self, Self::Error> {
        setup.settings().register(catalog());
        Ok(Self)
    }
}

impl Application for Kastalia {
    type State = Graph;
    type Transaction = Edit;
    type Record = ();
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
