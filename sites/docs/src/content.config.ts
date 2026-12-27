/* ***
 *
 * Kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/**
 * The Collection Starlight Builds the Site From
 */

/* === Imports === */

// Third Party Imports
import { docsSchema } from "@astrojs/starlight/schema";
import { defineCollection } from "astro:content";

// Local Imports
import { guides } from "./guides";

/* === Constants === */

export const collections = {
  docs: defineCollection({ loader: guides(), schema: docsSchema() }),
};
