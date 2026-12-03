// Tests of tables.mjs, with Node's own test runner: node --test tools/themes/
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { readTables } from './tables.mjs';

const theme = "['', 'Task Proxy', 'light', 'Classic', '#000000 #111111 #222222 #333333 #444444 #555555 #666666']";
const tables = `const FONTS = { serif: 'Georgia, serif' };
const CAPS = new Set(['serif']);
const THEMES = [
    ${theme},
];
`;
const read = text => readTables(text, 'build-themes.mjs');

test('a division after an object or a block does not stop the tables being read', () => {
    const text = `const result = { valueOf: () => 6 } / 2;
function half() { return 1; } /x/.test('x') && run();
const ratio = (4) / 2 / 1;
${tables}`;
    const { FONTS, CAPS, THEMES } = read(text);
    assert.equal(FONTS.serif, 'Georgia, serif');
    assert.deepEqual([...CAPS], ['serif']);
    assert.equal(THEMES[0][1], 'Task Proxy');
});

test('a declaration in a comment, a template or a string carried over lines is not taken for one', () => {
    const text = `/*
const THEMES = [];
*/
const css = \`
const THEMES = [];
\`;
const s = 'a\\
const THEMES = [];';
${tables}`;
    assert.equal(read(text).THEMES.length, 1);
});

test('only a declaration starting a line counts, and one declared twice is refused', () => {
    assert.throws(() => read(tables.replace('const THEMES', '  const THEMES')), /has no const THEMES at the start of a line/);
    assert.throws(() => read(`${tables}const THEMES = [];\n`), /declares const THEMES more than once/);
});

test('an initializer that is more than a literal is refused', () => {
    assert.throws(() => read(tables.replace(/\];\n$/, '].concat(extra);\n')), /is more than a literal/);
    assert.throws(() => read(tables.replace("{ serif: 'Georgia, serif' }", "{ serif: 'Georgia, serif' } / 2")), /is more than a literal/);
});
