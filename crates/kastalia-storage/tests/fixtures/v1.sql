-- SPDX-License-Identifier: Apache-2.0
--
-- A schema version 1 graph. Version 1 was never released, but its schema is kept verbatim in
-- `schema.rs`, so this file records it as SQL. Never edit it: `SHA256SUMS` pins its bytes.

CREATE TABLE nodes (
    id INTEGER PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('page', 'block')),
    title TEXT NOT NULL DEFAULT '',
    content TEXT NOT NULL DEFAULT '',
    parent INTEGER,
    position INTEGER NOT NULL DEFAULT 0,
    collapsed INTEGER NOT NULL DEFAULT 0,
    journal INTEGER
);
CREATE INDEX nodes_parent ON nodes (parent, position);
CREATE INDEX nodes_journal ON nodes (journal) WHERE journal IS NOT NULL;

CREATE TABLE properties (
    node INTEGER NOT NULL,
    key TEXT NOT NULL,
    kind TEXT NOT NULL,
    value TEXT NOT NULL,
    PRIMARY KEY (node, key)
) WITHOUT ROWID;

CREATE TABLE refs (
    source INTEGER NOT NULL,
    target TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('link', 'tag'))
);
CREATE INDEX refs_source ON refs (source);
CREATE INDEX refs_target ON refs (target);

INSERT INTO nodes VALUES (1, 'page', 'Rust', '', NULL, 0, 0, NULL);
INSERT INTO nodes VALUES (4, 'block', '', 'read about [[Typst]] and #gpui', 1, 1, 0, NULL);
INSERT INTO nodes VALUES (2, 'block', '', 'ownership *matters*', 1, 0, 1, NULL);
INSERT INTO nodes VALUES (3, 'block', '', 'borrowing, see `&mut`', 2, 0, 0, NULL);
INSERT INTO nodes VALUES (5, 'page', 'Dec 12th, 2026', '', NULL, 0, 0, 20261212);
INSERT INTO nodes VALUES (6, 'block', '', 'read the [[Rust]] book', 5, 0, 0, NULL);
INSERT INTO nodes VALUES (7, 'page', 'Typst', '', NULL, 0, 0, NULL);
INSERT INTO nodes VALUES (8, 'block', '', 'inline $x^2$', 7, 0, 0, NULL);

INSERT INTO properties VALUES (1, 'favorite', 'checkbox', 'true');
INSERT INTO properties VALUES (1, 'rating', 'number', '4.5');
INSERT INTO properties VALUES (1, 'summary', 'text', 'a systems language');
INSERT INTO properties VALUES (6, 'scheduled', 'date', '2026-12-14');

INSERT INTO refs VALUES (4, 'typst', 'link');
INSERT INTO refs VALUES (4, 'gpui', 'tag');
INSERT INTO refs VALUES (6, 'rust', 'link');

PRAGMA user_version = 1;
