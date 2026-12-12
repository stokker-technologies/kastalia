/* ***
 *
 * Syllogos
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
use syllogos_domain::{Edit, Graph, catalog};

/* === Constants === */

/* === Macros === */

/* === Type Aliases === */

pub type Runtime = harmos_runtime::Runtime<Syllogos>;

pub type StateManager = harmos_runtime::state::StateManager<Syllogos>;

/* === Structs === */

pub struct Syllogos;

/* === Enums === */

/* === Traits === */

/* === Implementations === */

impl Lifecycle for Syllogos {
    type Config = ();
    type Error = Infallible;
    type Context = Startup<Self>;

    async fn prepare((): (), setup: &mut Setup<Self>) -> Result<Self, Self::Error> {
        setup.settings().register(catalog());
        Ok(Self)
    }
}

impl Application for Syllogos {
    type State = Graph;
    type Transaction = Edit;
    type Record = ();
}

/* === Public Functions === */

/* === Private Functions === */

/* === Tests === */
