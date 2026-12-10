import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import test from 'node:test';

import type {
  AstOrigin,
  AstPatchPayload,
  OrganizeAction,
  RenderOptions,
  SetlistEdit,
  SetlistView,
} from '../src/ipc/types.ts';
import { EFFECT_CONTROLS } from '../src/lib/manipSpecs.ts';

const REPO_ROOT = join(import.meta.dirname, '..', '..');
const CLIENT_PATH = join(REPO_ROOT, 'ui', 'src', 'ipc', 'client.ts');
const MAIN_RS_PATH = join(REPO_ROOT, 'crates', 'mix-tauri', 'src', 'main.rs');
const V2_RS_PATH = join(REPO_ROOT, 'crates', 'mix-tauri', 'src', 'v2.rs');
const FIXTURE_PATH = join(import.meta.dirname, 'fixtures', 'ipc', 'contract.json');

const TAURI_INJECTED_TYPES = new Set([
  'State',
  'AppHandle',
  'Window',
  'WebviewWindow',
  'Runtime',
]);

function camelToSnake(name: string): string {
  return name.replace(/[A-Z]/g, (c, i) => (i === 0 ? c.toLowerCase() : `_${c.toLowerCase()}`));
}

/** Splits a comma-separated list at depth 0 across `()`, `<>`, `[]`, `{}`. */
function splitTopLevelCommas(text: string, allowSingleQuote = true): string[] {
  const parts: string[] = [];
  let depthParen = 0;
  let depthAngle = 0;
  let depthBracket = 0;
  let depthBrace = 0;
  let start = 0;
  let inString: string | null = null;
  for (let i = 0; i < text.length; i += 1) {
    const ch = text[i];
    if (inString) {
      if (ch === '\\') {
        i += 1;
        continue;
      }
      if (ch === inString) inString = null;
      continue;
    }
    if (ch === '/' && text[i + 1] === '/') {
      const nl = text.indexOf('\n', i + 2);
      if (nl < 0) break;
      i = nl;
      continue;
    }
    if (ch === '"' || ch === '`' || (allowSingleQuote && ch === "'")) {
      inString = ch;
      continue;
    }
    if (ch === '(') depthParen += 1;
    else if (ch === ')') depthParen -= 1;
    else if (ch === '<') depthAngle += 1;
    else if (ch === '>' && text[i - 1] !== '=') depthAngle -= 1;
    else if (ch === '[') depthBracket += 1;
    else if (ch === ']') depthBracket -= 1;
    else if (ch === '{') depthBrace += 1;
    else if (ch === '}') depthBrace -= 1;
    else if (
      ch === ',' &&
      depthParen === 0 &&
      depthAngle === 0 &&
      depthBracket === 0 &&
      depthBrace === 0
    ) {
      const piece = text.slice(start, i).trim();
      if (piece) parts.push(piece);
      start = i + 1;
    }
  }
  const tail = text.slice(start).trim();
  if (tail) parts.push(tail);
  return parts;
}

/** Returns the index of the closing delimiter matching `openIdx` (skipping strings/comments). */
function findMatching(
  text: string,
  openIdx: number,
  openChar: string,
  closeChar: string,
  allowSingleQuote = true,
): number {
  let depth = 0;
  let inString: string | null = null;
  for (let i = openIdx; i < text.length; i += 1) {
    const ch = text[i];
    if (inString) {
      if (ch === '\\') {
        i += 1;
        continue;
      }
      if (ch === inString) inString = null;
      continue;
    }
    if (ch === '/' && text[i + 1] === '/') {
      const nl = text.indexOf('\n', i + 2);
      if (nl < 0) break;
      i = nl;
      continue;
    }
    if (ch === '"' || ch === '`' || (allowSingleQuote && ch === "'")) {
      inString = ch;
      continue;
    }
    if (ch === openChar) depth += 1;
    else if (ch === closeChar) {
      depth -= 1;
      if (depth === 0) return i;
    }
  }
  throw new Error(`Unmatched ${openChar} at index ${openIdx}`);
}

interface RustCommandSpec {
  name: string;
  params: { name: string; optional: boolean }[];
}

function parseRegisteredHandlers(mainRs: string): Set<string> {
  const marker = 'tauri::generate_handler![';
  const idx = mainRs.indexOf(marker);
  assert.ok(idx >= 0, 'tauri::generate_handler![] must exist in main.rs');
  const openBracket = idx + marker.length - 1;
  const closeBracket = findMatching(mainRs, openBracket, '[', ']', false);
  const body = mainRs.slice(openBracket + 1, closeBracket);
  const names = new Set<string>();
  for (const raw of body.split(',')) {
    const cleaned = raw.replace(/\/\/[^\n]*/g, '').trim();
    if (!cleaned) continue;
    const leaf = cleaned.split('::').pop()?.trim() ?? '';
    if (leaf) names.add(leaf);
  }
  return names;
}

function parseTauriCommands(sources: string[]): Map<string, RustCommandSpec> {
  const commands = new Map<string, RustCommandSpec>();
  const attrRe =
    /#\[tauri::command\]\s*(?:#\[[^\]]+\]\s*)*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+([a-zA-Z0-9_]+)\s*\(/g;
  for (const src of sources) {
    for (const match of src.matchAll(attrRe)) {
      const name = match[1];
      const openParen = (match.index ?? 0) + match[0].length - 1;
      const closeParen = findMatching(src, openParen, '(', ')', false);
      const rawParams = src.slice(openParen + 1, closeParen);
      const params: { name: string; optional: boolean }[] = [];
      for (const param of splitTopLevelCommas(rawParams, false)) {
        const colon = param.indexOf(':');
        if (colon < 0) continue;
        const paramName = param.slice(0, colon).trim().replace(/^mut\s+/, '');
        const paramType = param.slice(colon + 1).trim();
        const rootType = paramType.split('<')[0]?.split('::').pop()?.trim() ?? '';
        if (TAURI_INJECTED_TYPES.has(rootType)) continue;
        params.push({ name: paramName, optional: rootType === 'Option' });
      }
      commands.set(name, { name, params });
    }
  }
  return commands;
}

function parseEmittedEvents(sources: string[]): Set<string> {
  const events = new Set<string>();
  const emitRe = /\.emit\(\s*"([^"]+)"/g;
  for (const src of sources) {
    for (const m of src.matchAll(emitRe)) {
      events.add(m[1]);
    }
  }
  return events;
}

interface ClientInvokeCall {
  command: string;
  args: string[];
}

function parseClientInvokes(clientTs: string): ClientInvokeCall[] {
  const calls: ClientInvokeCall[] = [];
  const invokeRe = /\binvoke(?:<[^>]*>)?\s*\(/g;
  for (const match of clientTs.matchAll(invokeRe)) {
    const openParen = (match.index ?? 0) + match[0].length - 1;
    const closeParen = findMatching(clientTs, openParen, '(', ')');
    const inner = clientTs.slice(openParen + 1, closeParen);
    const args = splitTopLevelCommas(inner);
    assert.ok(args.length >= 1, `invoke call missing command name: ${inner}`);
    const cmdMatch = args[0].match(/^['"]([^'"]+)['"]$/);
    assert.ok(cmdMatch, `invoke command must be a string literal, got: ${args[0]}`);
    const command = cmdMatch[1];
    let keys: string[] = [];
    if (args.length >= 2) {
      const argObj = args[1].trim();
      assert.ok(argObj.startsWith('{') && argObj.endsWith('}'), `expected object literal in ${command}: ${argObj}`);
      const objInner = argObj.slice(1, -1);
      keys = splitTopLevelCommas(objInner).map((entry) => {
        const colon = entry.indexOf(':');
        const rawKey = (colon >= 0 ? entry.slice(0, colon) : entry).trim();
        return camelToSnake(rawKey);
      });
    }
    calls.push({ command, args: keys });
  }
  return calls;
}

function parseClientListens(clientTs: string): string[] {
  const events: string[] = [];
  const listenRe = /\blisten(?:<[^>]*>)?\s*\(\s*['"]([^'"]+)['"]/g;
  for (const m of clientTs.matchAll(listenRe)) {
    events.push(m[1]);
  }
  return events;
}

// Type-checked samples mirroring ui/tests/fixtures/ipc/contract.json so svelte-check
// verifies every DTO union variant and nested field against src/ipc/types.ts.
const ORIGIN_A: AstOrigin = {
  node_id: 10,
  byte_start: 40,
  byte_end: 55,
  template_call_id: null,
  stmt_id: 3,
  song: 1,
};

const ORIGIN_B: AstOrigin = {
  node_id: 11,
  byte_start: 56,
  byte_end: 70,
  template_call_id: 2,
  stmt_id: 3,
  song: null,
};

const ORIGIN_LEFT: AstOrigin = {
  node_id: 13,
  byte_start: 80,
  byte_end: 95,
  template_call_id: null,
  stmt_id: 5,
  song: 1,
};

const ORIGIN_RIGHT: AstOrigin = {
  node_id: 14,
  byte_start: 96,
  byte_end: 110,
  template_call_id: null,
  stmt_id: 6,
  song: 1,
};

const ORIGIN_EXTEND: AstOrigin = {
  node_id: 15,
  byte_start: 120,
  byte_end: 135,
  template_call_id: null,
  stmt_id: 7,
  song: 2,
};

const TYPED_AST_PATCHES: AstPatchPayload[] = [
  { kind: 'ReplaceSpan', byte_start: 10, byte_end: 25, replacement: 'volume(0.8)' },
  { kind: 'UpdateKeyframe', origin: ORIGIN_A, replacement: '1.0 at beat 8' },
  { kind: 'DeleteKeyframe', origin: ORIGIN_B },
  { kind: 'InsertRampPoint', stmt_id: 4, after_node_id: 12, replacement: 'to 0.5 at beat 16' },
  { kind: 'ConnectKeyframes', left: ORIGIN_LEFT, right: ORIGIN_RIGHT },
  { kind: 'SetSegmentCurve', left: ORIGIN_LEFT, right: ORIGIN_RIGHT, curve: 's-curve' },
  { kind: 'ExtendFromPoint', anchor: ORIGIN_EXTEND, replacement: 'to 0.0 at beat 32', beat_is_after: true },
  { kind: 'UpdateKeyframe', origin: ORIGIN_A, value: '75%', beat: 24 },
  { kind: 'DeleteStatements', ids: [7, 8] },
  { kind: 'UnrollTemplate', call_id: 2 },
];

const TYPED_SETLIST_EDITS: SetlistEdit[] = [
  { kind: 'insert', index: 0, flac_paths: ['/music/a.flac', '/music/b.flac'] },
  { kind: 'remove', uid: 1 },
  { kind: 'replace', uid: 2, flac_path: '/music/c.flac' },
  { kind: 'move_range', first: 0, last: 1, before: null },
  { kind: 'set_joint', uid: 1, choice: 'auto' },
  { kind: 'set_master_bpm', bpm: 126.0 },
  { kind: 'set_song_bpm', uid: 2, bpm: null },
  { kind: 'rename', name: 'Friday Set' },
];

const TYPED_ORGANIZE_ACTIONS: OrganizeAction[] = [
  { kind: 'create_folder', name: 'House', parent: null },
  { kind: 'rename_folder', id: 'f1', name: 'Deep House' },
  { kind: 'move_folder', id: 'f1', parent: 'f0' },
  { kind: 'delete_folder', id: 'f1' },
  { kind: 'move_songs', hashes: ['aa', 'bb'], folder: 'f1' },
  { kind: 'create_crate', name: 'Opener' },
  { kind: 'rename_crate', id: 'c1', name: 'Warmup' },
  { kind: 'delete_crate', id: 'c1' },
  { kind: 'add_to_crate', id: 'c1', hashes: ['aa'] },
  { kind: 'remove_from_crate', id: 'c1', hashes: ['aa'] },
];

const TYPED_RENDER_OPTIONS: RenderOptions = {
  block_size: 1024,
  click_track: false,
  solo_deck: 'A',
  muted_decks: ['B'],
};

const SAMPLE_SETLIST_VIEW: SetlistView = {
  path: '/sets/t.set',
  name: 't',
  master_bpm: null,
  total_beats: 512,
  total_sec: 256,
  songs: [
    {
      uid: 1,
      hash: 'aa',
      file: 'aa.flac',
      path: '/music/aa.flac',
      title: 'Song A',
      artist: null,
      found: true,
      rendered: false,
      bpm: 120,
      body_bpm: 120,
      bpm_override: null,
      deck: 'A',
      start_beat: 0,
      start_sec: 0,
      duration_beats: 256,
      duration_sec: 128,
    },
  ],
  joints: [
    {
      from_uid: 1,
      to_uid: 2,
      kind: 'auto',
      choice: 'resolve',
      pinned_id: null,
      transition: {
        id: 't1',
        name: 'Auto',
        length: 16,
        exit: 240,
        entry: 0,
        is_default: false,
        revision: 1,
        effects: 0,
        clips: 0,
      },
      at_beat: 240,
      at_sec: 120,
      variants: [],
    },
  ],
  warnings: [],
  error: null,
  can_undo: false,
  can_redo: false,
  editing: {
    setlist: '/sets/t.set',
    from_uid: 1,
    to_uid: 2,
    kind: 'auto',
    name: 'Auto',
    id: 't1',
    workspace: '/tmp/ws.mix',
    track_uid: null,
  },
  live_rules: {
    lock_min_beats: 16,
    lock_min_sec: 8,
    started_guard_beats: 2,
  },
  chain: null,
};

test('every invoke command and argument key in client.ts matches Rust tauri commands', () => {
  const mainRs = readFileSync(MAIN_RS_PATH, 'utf8');
  const v2Rs = readFileSync(V2_RS_PATH, 'utf8');
  const clientTs = readFileSync(CLIENT_PATH, 'utf8');

  const handlers = parseRegisteredHandlers(mainRs);
  const commands = parseTauriCommands([mainRs, v2Rs]);
  const calls = parseClientInvokes(clientTs);

  assert.ok(calls.length > 50, `expected >50 invokes in client.ts, found ${calls.length}`);

  for (const call of calls) {
    assert.ok(handlers.has(call.command), `command '${call.command}' is not in generate_handler![]`);
    const spec = commands.get(call.command);
    assert.ok(spec, `command '${call.command}' has no #[tauri::command] fn`);
    const rustNames = spec.params.map((p) => p.name);
    for (const key of call.args) {
      assert.ok(
        rustNames.includes(key),
        `command '${call.command}' passes unknown arg '${key}' (Rust params: ${rustNames.join(', ')})`,
      );
    }
    for (const p of spec.params) {
      assert.ok(
        call.args.includes(p.name),
        `command '${call.command}' omits Rust param '${p.name}' in client.ts`,
      );
    }
  }
});

test('waveform peaks travel as raw texel bytes, not JSON', () => {
  const mainRs = readFileSync(MAIN_RS_PATH, 'utf8');
  const clientTs = readFileSync(CLIENT_PATH, 'utf8');
  const rustFn = mainRs.match(/fn get_waveform_peaks\([^)]*\)\s*->\s*([^{]+)\{/);
  assert.ok(rustFn, 'get_waveform_peaks not found in main.rs');
  assert.match(rustFn[1], /tauri::ipc::Response/);
  const clientFn = clientTs.match(/getWaveformPeaks\([^)]*\):\s*Promise<([^>]+)>/);
  assert.ok(clientFn, 'getWaveformPeaks not found in client.ts');
  assert.equal(clientFn[1], 'PeakTexels');
  assert.match(clientTs, /instanceof ArrayBuffer \? new Uint8Array\(raw\)/);
});

test('every listen event in client.ts is emitted by mix-tauri', () => {
  const mainRs = readFileSync(MAIN_RS_PATH, 'utf8');
  const v2Rs = readFileSync(V2_RS_PATH, 'utf8');
  const clientTs = readFileSync(CLIENT_PATH, 'utf8');

  const emitted = parseEmittedEvents([mainRs, v2Rs]);
  const listened = parseClientListens(clientTs);

  assert.ok(listened.length >= 4, `expected >=4 listeners in client.ts, got ${listened.length}`);
  for (const event of listened) {
    assert.ok(emitted.has(event), `event '${event}' listened in client.ts is never emitted in Rust`);
  }
});

test('shared IPC fixtures match TypeScript payload types and SetlistView keys', () => {
  const fixture = JSON.parse(readFileSync(FIXTURE_PATH, 'utf8'));

  assert.deepEqual(fixture.astPatches, TYPED_AST_PATCHES);
  assert.deepEqual(fixture.setlistEdits, TYPED_SETLIST_EDITS);
  assert.deepEqual(fixture.organizeActions, TYPED_ORGANIZE_ACTIONS);
  assert.deepEqual(fixture.renderOptions, TYPED_RENDER_OPTIONS);

  const sortedKeys = (obj: object) => Object.keys(obj).sort();
  assert.deepEqual(sortedKeys(SAMPLE_SETLIST_VIEW), fixture.setlistViewKeys.root);
  assert.deepEqual(sortedKeys(SAMPLE_SETLIST_VIEW.songs[0]), fixture.setlistViewKeys.song);
  assert.deepEqual(sortedKeys(SAMPLE_SETLIST_VIEW.joints[0]), fixture.setlistViewKeys.joint);
  assert.deepEqual(
    sortedKeys(SAMPLE_SETLIST_VIEW.joints[0].transition),
    fixture.setlistViewKeys.transition,
  );
  assert.ok(SAMPLE_SETLIST_VIEW.editing !== null);
  assert.deepEqual(sortedKeys(SAMPLE_SETLIST_VIEW.editing), fixture.setlistViewKeys.editing);
  assert.deepEqual(sortedKeys(SAMPLE_SETLIST_VIEW.live_rules), fixture.setlistViewKeys.live_rules);
});

test('EFFECT_CONTROLS schema matches Rust FX_SETTINGS keys, fields, and bounds', () => {
  const irRs = readFileSync(join(REPO_ROOT, 'crates', 'mix-types', 'src', 'ir.rs'), 'utf8');
  const rustSettings = new Map<string, { field: string; min: number; max: number }>();
  const re =
    /fx_setting!\(\s*"([^"]+)"\s*,\s*(?:Some\("[^"]+"\)|None)\s*,\s*([a-z0-9_]+)\s*,\s*(-?[0-9.]+)\s*,\s*(-?[0-9.]+)\s*,/g;
  for (const m of irRs.matchAll(re)) {
    rustSettings.set(m[1], { field: m[2], min: Number(m[3]), max: Number(m[4]) });
  }
  assert.ok(rustSettings.size >= 29, `expected >=29 FX_SETTINGS, found ${rustSettings.size}`);

  for (const controls of Object.values(EFFECT_CONTROLS)) {
    if (!controls) continue;
    for (const c of controls) {
      const rust = rustSettings.get(c.key);
      assert.ok(rust, `EFFECT_CONTROLS key '${c.key}' missing from Rust FX_SETTINGS`);
      assert.equal(c.field, rust.field, `field mismatch for '${c.key}'`);
      if (c.uiMin === undefined) {
        assert.equal(c.min, rust.min, `min mismatch for '${c.key}'`);
      } else {
        assert.ok(c.min >= rust.min, `uiMin below Rust min for '${c.key}'`);
      }
      if (c.uiMax === undefined) {
        assert.equal(c.max, rust.max, `max mismatch for '${c.key}'`);
      } else {
        assert.ok(c.max <= rust.max, `uiMax above Rust max for '${c.key}'`);
      }
    }
  }
});
