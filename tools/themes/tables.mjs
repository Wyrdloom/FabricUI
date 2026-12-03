// Reads the FONTS, CAPS and THEMES tables from Task Proxy's tools/themes/build-themes.mjs for generate.mjs. The file is
// read as text and parsed as data, never imported or run (see generate.mjs). Its tests are tables.test.mjs:
//
//     node --test tools/themes/

/**
 * The FONTS, CAPS and THEMES tables of `text`, the build-themes.mjs read from `source` (named in messages), checked.
 * Anything else stops the script with a message.
 */
export function readTables(text, source) {
    /**
     * Reads one literal from `text` at `at`: objects, arrays, strings, numbers, true, false and null, with comments,
     * trailing commas and unquoted keys. It is parsed as data, never run, so the file can't do anything but fail to
     * parse.
     */
    function literal(at) {
        let i = at;
        const fail = what => {
            const line = text.slice(0, i).split('\n').length;
            throw new Error(`${source}:${line}: ${what}`);
        };
        const space = () => {
            for (;;) {
                if (/\s/.test(text[i] ?? '')) i++;
                else if (text.startsWith('//', i)) i = text.includes('\n', i) ? text.indexOf('\n', i) : text.length;
                else if (text.startsWith('/*', i)) {
                    const close = text.indexOf('*/', i + 2);
                    if (close < 0) fail('comment never ends');
                    i = close + 2;
                } else return;
            }
        };
        const escapes = { n: '\n', t: '\t', r: '\r', b: '\b', f: '\f', v: '\v', 0: '\0' };
        const string = () => {
            const quote = text[i++];
            let out = '';
            for (;;) {
                const c = text[i++];
                if (c === undefined) fail('string never ends');
                if (c === quote) return out;
                if (quote === '`' && c === '$' && text[i] === '{') fail('template strings with ${} are not data');
                if (c !== '\\') {
                    if (c === '\n' && quote !== '`') fail('string never ends');
                    out += c;
                    continue;
                }
                const e = text[i++];
                if (e === 'u') {
                    const hex = text[i] === '{' ? text.slice(i + 1, text.indexOf('}', i)) : text.slice(i, i + 4);
                    if (!/^[0-9a-fA-F]{1,6}$/.test(hex)) fail('bad \\u escape');
                    i += text[i] === '{' ? hex.length + 2 : 4;
                    out += String.fromCodePoint(parseInt(hex, 16));
                } else if (e === 'x') {
                    const hex = text.slice(i, i + 2);
                    if (!/^[0-9a-fA-F]{2}$/.test(hex)) fail('bad \\x escape');
                    i += 2;
                    out += String.fromCharCode(parseInt(hex, 16));
                } else if (e === '\n') {
                    // A line continuation adds nothing.
                } else out += escapes[e] ?? e;
            }
        };
        const value = () => {
            space();
            const c = text[i];
            if (c === '"' || c === "'" || c === '`') return string();
            if (c === '[') {
                i++;
                const out = [];
                for (;;) {
                    space();
                    if (text[i] === ']') return i++, out;
                    out.push(value());
                    space();
                    if (text[i] === ',') i++;
                    else if (text[i] !== ']') fail('expected , or ]');
                }
            }
            if (c === '{') {
                i++;
                const out = Object.create(null);
                for (;;) {
                    space();
                    if (text[i] === '}') return i++, out;
                    let key;
                    if (text[i] === '"' || text[i] === "'") key = string();
                    else {
                        const m = /^[A-Za-z_$][\w$]*/.exec(text.slice(i, i + 256));
                        if (!m) fail('expected a key');
                        key = m[0];
                        i += key.length;
                    }
                    space();
                    if (text[i++] !== ':') fail(`expected : after ${key}`);
                    out[key] = value();
                    space();
                    if (text[i] === ',') i++;
                    else if (text[i] !== '}') fail('expected , or }');
                }
            }
            const m = /^(?:-?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?|true|false|null)(?![\w$])/.exec(text.slice(i, i + 64));
            if (!m) fail('expected a literal');
            i += m[0].length;
            return m[0] === 'true' ? true : m[0] === 'false' ? false : m[0] === 'null' ? null : Number(m[0]);
        };
        const out = value();
        return { value: out, end: i };
    }

    /** The line `at` is on, for messages. */
    const lineOf = at => text.slice(0, at).split('\n').length;

    /** Whitespace and comments from `at`: where they end, and whether a line ended in them. */
    function gap(at) {
        let i = at;
        let newline = false;
        for (;;) {
            if (/\s/.test(text[i] ?? '')) {
                if (text[i] === '\n') newline = true;
                i++;
            }
            else if (text.startsWith('//', i)) i = text.includes('\n', i) ? text.indexOf('\n', i) : text.length;
            else if (text.startsWith('/*', i)) {
                const close = text.indexOf('*/', i + 2);
                if (close < 0) throw new Error(`${source}:${lineOf(i)}: comment never ends`);
                newline ||= text.slice(i, close).includes('\n');
                i = close + 2;
            } else return { end: i, newline };
        }
    }

    /**
     * Every `const NAME =` that starts a line, by name, each where its initializer starts. Telling a regular expression
     * from a division takes a whole JavaScript parser, which Node doesn't offer, so the file isn't read as code: only
     * the starts of lines are looked at, as Task Proxy's build-themes.mjs declares its tables, and a line inside a
     * block comment or a template string is passed over (only those and strings are followed from line to line).
     * Whatever else the file holds, a division or a regular expression, can't stop the script. One holding a quote or a
     * comment's opening could hide a declaration, which stops it with a message; and whatever is taken must still be
     * declared once and be nothing but a literal (`constant`) that passes the checks below.
     */
    function lineStartConstants() {
        const found = new Map();
        let comment = false;
        let template = false;
        let quote = null;
        let start = 0;
        text.split('\n').forEach((line, n) => {
            if (!comment && !template && !quote) {
                const m = /^const\s+([A-Za-z_$][\w$]*)\s*=(?![=>])/.exec(line);
                if (m) {
                    if (!found.has(m[1])) found.set(m[1], []);
                    found.get(m[1]).push({ at: start + m[0].length, line: n + 1 });
                }
            }
            // What the line leaves open for the next: a block comment, a template, or a string continued with a \
            let j = 0;
            for (; j < line.length; j++) {
                const c = line[j];
                if (comment) {
                    if (c === '*' && line[j + 1] === '/') comment = false, j++;
                } else if (template || quote) {
                    if (c === '\\') j++;
                    else if (c === (template ? '`' : quote)) template = false, quote = null;
                } else if (c === '/' && line[j + 1] === '/') break;
                else if (c === '/' && line[j + 1] === '*') comment = true, j++;
                else if (c === '"' || c === "'") quote = c;
                else if (c === '`') template = true;
            }
            // A string ends with its line unless a \ carried it over
            if (quote && j === line.length) quote = null;
            start += line.length + 1;
        });
        return found;
    }
    const constants = lineStartConstants();

    /**
     * The value of `const NAME = <literal>;` at the start of a line, or, with `call` (a pattern such as
     * `new\s+Set\s*\(`), `const NAME = new Set(<literal>);`. The whole initializer must be that: anything after the
     * literal, such as `.concat(...)` or a second argument, stops the script, as does a name declared more than once.
     */
    function constant(name, call) {
        const found = constants.get(name) ?? [];
        if (found.length === 0) throw new Error(`${source} has no const ${name} at the start of a line`);
        if (found.length > 1) throw new Error(`${source} declares const ${name} more than once (lines ${found.map(f => f.line).join(', ')})`);
        let at = gap(found[0].at).end;
        const fail = (where, what) => {
            throw new Error(`${source}:${lineOf(where)}: const ${name} ${what}`);
        };
        if (call) {
            const m = new RegExp(`^(?:${call})`).exec(text.slice(at, at + 256));
            if (!m) fail(at, `isn't ${call.replace(/\\s[*+]/g, ' ').replace(/\\/g, '')}<literal>)`);
            at += m[0].length;
        }
        const { value, end } = literal(at);
        let next = gap(end);
        if (call) {
            if (text[next.end] !== ')') fail(next.end, 'has more than one argument');
            next = gap(next.end + 1);
        }
        // The statement ends: a ;, the end of the file, or a line break before something that can't continue it
        const rest = text.slice(next.end);
        const ends = rest === '' || rest[0] === ';' || (next.newline && /^[A-Za-z_$]/.test(rest) && !/^(?:in|instanceof|of)(?![\w$])/.test(rest));
        if (!ends) fail(next.end, `is more than a literal: ${JSON.stringify(rest.slice(0, 20))} follows it`);
        return value;
    }

    // Strings go into Rust source and its comments, so none may hold a line break or other control character.
    const isString = v => typeof v === 'string' && !/[\u0000-\u001f\u007f]/.test(v);
    const FONTS = constant('FONTS');
    if (Object.prototype.toString.call(FONTS) !== '[object Object]' || Array.isArray(FONTS) || !Object.values(FONTS).every(isString)) {
        throw new Error(`${source}: FONTS must be an object of one-line font stacks`);
    }
    for (const name of Object.keys(FONTS)) {
        if (!/^[a-z][a-z0-9]*$/.test(name)) throw new Error(`${source}: font name "${name}" isn't a plain lowercase word`);
    }
    const capsList = constant('CAPS', 'new\\s+Set\\s*\\(');
    if (!Array.isArray(capsList) || !capsList.every(isString)) throw new Error(`${source}: CAPS must be a list of font names`);
    const CAPS = new Set(capsList);
    const THEMES = constant('THEMES');
    if (!Array.isArray(THEMES)) throw new Error(`${source}: THEMES must be a list`);
    for (const row of THEMES) {
        // value, name, scheme, category, colors, then font, texture, mark, heading, segment and how far, all optional.
        if (!Array.isArray(row) || row.length < 5 || row.length > 11 || !row.every(isString)) {
            throw new Error(`${source}: each theme must be a list of 5 to 11 one-line strings, not ${JSON.stringify(row)}`);
        }
        const [value, , scheme, , colors] = row;
        if (!/^[a-z0-9-]*$/.test(value)) throw new Error(`${source}: theme id "${value}" isn't lowercase words and dashes`);
        if (scheme !== 'light' && scheme !== 'dark') throw new Error(`${value}: scheme "${scheme}" isn't light or dark`);
        if (!/^#[0-9a-fA-F]{6}( #[0-9a-fA-F]{6}){6}$/.test(colors)) throw new Error(`${value}: colours must be seven #rrggbb`);
    }
    return { FONTS, CAPS, THEMES };
}
