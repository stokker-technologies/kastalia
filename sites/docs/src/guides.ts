/* ***
 *
 * Kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

/**
 * Read the Public Pages in Place, Without Copies
 */

/* === Imports === */

// Standard Library Imports
import { readFileSync } from "node:fs";
import { dirname, isAbsolute, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

// Third Party Imports
import { glob, type Loader } from "astro/loaders";
import type { Definition, Image, Link, Root } from "mdast";
import { visit } from "unist-util-visit";

// Local Imports
import { PAGES } from "./pages";

/* === Constants === */

const REPOSITORY = "https://github.com/stokker-technologies/kastalia/blob/dev/";

/* === Types === */

export interface Routes {
  /** The Repository Root. */
  root: string;
  /** The Base Path, With a Slash at Both Ends. */
  base: string;
  /** The Repository Browser Prefix for Files That Are Not on the Site. */
  source: string;
}

/* === Public Functions === */

/** Load the Public Pages, Taking Each Title From Its First Heading. */
export function guides(): Loader {
  const files = glob({
    base: "../..",
    pattern: PAGES.map((page) => page.file),
    generateId: ({ entry }) => PAGES.find((page) => page.file === entry)?.slug ?? entry,
  });
  return {
    name: "kastalia-guides",
    load: (context) =>
      files.load({
        ...context,
        parseData: (entry) => {
          const path = entry.filePath && resolve(fileURLToPath(context.config.root), entry.filePath);
          return context.parseData({ ...entry, data: { title: path ? title(path, entry.id) : entry.id, ...entry.data } });
        },
      }),
  };
}

/** Drop the Heading That Became the Title, Route Relative Links and Pair Light Pictures With Dark Ones. */
export function remarkGuides(routes: Routes) {
  return () => (tree: Root, file: { path?: string }) => {
    if (!file.path) {
      return;
    }
    const heading = tree.children.findIndex((node) => node.type === "heading" && node.depth === 1);
    if (heading !== -1) {
      tree.children.splice(heading, 1);
    }
    const from = dirname(resolve(file.path));
    visit(tree, ["link", "definition"], (node) => {
      const target = node as Link | Definition;
      target.url = route(routes, from, target.url);
    });
    visit(tree, "image", (node: Image, index, parent) => {
      if (!parent || index === undefined || !node.url.endsWith("-light.png")) {
        return;
      }
      const dark: Image = { ...node, url: node.url.replace(/-light\.png$/, "-dark.png") };
      // Starlight's Classes Show One Picture per Theme.
      node.data = { hProperties: { class: "dark:sl-hidden" } };
      dark.data = { hProperties: { class: "light:sl-hidden" } };
      parent.children.splice(index + 1, 0, dark);
      return index + 2;
    });
  };
}

/* === Private Functions === */

function route(routes: Routes, from: string, address: string): string {
  // Package Pages Name the Repository in Full, Because Registries Show Them Too.
  const url = address.startsWith(REPOSITORY) ? relative(from, resolve(routes.root, address.slice(REPOSITORY.length))) : address;
  if (/^[a-z][a-z0-9+.-]*:/i.test(url) || url.startsWith("#") || url.startsWith("/") || url === "") {
    return url;
  }
  const [path, fragment] = url.split("#", 2);
  const anchor = fragment ? `#${fragment}` : "";
  const target = relative(routes.root, resolve(from, decodeURI(path))).split(sep).join("/");
  if (target.startsWith("..") || isAbsolute(target)) {
    throw new Error(`${url} leaves the repository`);
  }
  const page = PAGES.find((candidate) => candidate.file === target);
  if (page) {
    return `${routes.base}${page.slug === "index" ? "" : `${page.slug}/`}${anchor}`;
  }
  return `${routes.source}${target}${anchor}`;
}

function title(path: string, fallback: string): string {
  return readFileSync(path, "utf-8").match(/^#\s+(.+?)\s*$/m)?.[1] ?? fallback;
}
