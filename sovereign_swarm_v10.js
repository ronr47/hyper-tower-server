// =============================================================================
// SOVEREIGN SWARM v10 — QUANTUM-CLASSICAL OFFLINE ORBITAL WORKSTATION
// Single 64-byte-aligned ArrayBuffer Arena · Zero-GC Frame Loop
// Offline Textures + CDN Fallback · Local TLE Parser (data/stations.tle)
// Zero-GC Binary Min-Heap Dijkstra · Dynamic LOS Auto-Reroute (0.5s watch)
// Live WS Telemetry Bridge (ws://127.0.0.1:8890) · Exponential Backoff
// Post-Quantum Ring-LWE Signatures · BB84 QKD · QUBO · Surface-Code QEC
// Auto-Discovering Chained-Command AI Copilot (Ollama 127.0.0.1:18080)
// Frozen Pinhole API: window.SOVEREIGN_SWARM.controls
// =============================================================================

const STORAGE_KEY_BIN  = 'SOVEREIGN_SWARM_V10_BIN';
const STORAGE_KEY_META = 'SOVEREIGN_SWARM_V10_META';
const WS_TELEM_URL     = 'ws://127.0.0.1:8890';
const OLLAMA_BASE      = 'http://127.0.0.1:18080';

const EARTH_RADIUS = 1.65;
const EARTH_R_SQ   = EARTH_RADIUS * EARTH_RADIUS;
const LOS_MIN_R_SQ = EARTH_R_SQ * 1.01;
const MIN_ALT      = EARTH_RADIUS + 0.14;

const AGENT_COUNT  = 360;
const FACTION_CNT  = 3;
const STATION_CNT  = 12;
const MAX_EDGES    = 2200;
const MAX_UPLINKS  = 64;
const MAX_PACKETS  = 280;
const MAX_WAVES    = 8;
const MAX_ROUTE_H  = 32;
const MAX_CONES    = 24;
const TELEM_LEN    = 120;

const GRID_DIM     = 16;
const GRID_CELLS   = GRID_DIM * GRID_DIM * GRID_DIM; // 4096
const GRID_OFFSET  = 8;
const CELL_SIZE    = 1.4;
const INV_CELL     = 1.0 / CELL_SIZE;
const NEIGHBOR_SQ  = CELL_SIZE * CELL_SIZE;
const SEP_DIST_SQ  = 0.42 * 0.42;
const ROUTE_HOP_SQ = 2.45 * 2.45;

// -----------------------------------------------------------------------------
// 1. Isomorphic Flat Arena (64-byte aligned slices inside one ArrayBuffer)
// -----------------------------------------------------------------------------
function align64(n) { return (n + 63) & ~63; }

const ARENA_OFFSETS = (() => {
  let off = 0;
  const alloc = (bytes) => { const cur = off; off += align64(bytes); return cur; };
  return {
    px:         alloc(AGENT_COUNT * 4),
    py:         alloc(AGENT_COUNT * 4),
    pz:         alloc(AGENT_COUNT * 4),
    vx:         alloc(AGENT_COUNT * 4),
    vy:         alloc(AGENT_COUNT * 4),
    vz:         alloc(AGENT_COUNT * 4),
    nx:         alloc(AGENT_COUNT * 4),
    ny:         alloc(AGENT_COUNT * 4),
    nz:         alloc(AGENT_COUNT * 4),
    energy:     alloc(AGENT_COUNT * 4),
    cooldown:   alloc(AGENT_COUNT * 4),
    faction:    alloc(AGENT_COUNT * 1),
    aiState:    alloc(AGENT_COUNT * 1),
    gridHead:   alloc(GRID_CELLS  * 2),
    gridNext:   alloc(AGENT_COUNT * 2),
    pktFrom:    alloc(MAX_PACKETS * 2),
    pktTo:      alloc(MAX_PACKETS * 2),
    pktT:       alloc(MAX_PACKETS * 4),
    pktTTL:     alloc(MAX_PACKETS * 1),
    pktActive:  alloc(MAX_PACKETS * 1),
    waveAge:    alloc(MAX_WAVES   * 4),
    waveStart:  alloc(MAX_WAVES   * 4),
    waveEnd:    alloc(MAX_WAVES   * 4),
    waveActive: alloc(MAX_WAVES   * 1),
    stWorld:    alloc(STATION_CNT * 3 * 4),
    dijkDist:   alloc(AGENT_COUNT * 4),
    dijkPrev:   alloc(AGENT_COUNT * 2),
    dijkVis:    alloc(AGENT_COUNT * 1),
    heapIdx:    alloc(AGENT_COUNT * 2),
    heapPos:    alloc(AGENT_COUNT * 2),
    routeNodes: alloc(MAX_ROUTE_H * 2),
    telemFps:   alloc(TELEM_LEN   * 4),
    telemEdges: alloc(TELEM_LEN   * 4),
    telemUp:    alloc(TELEM_LEN   * 4),
    telemPkt:   alloc(TELEM_LEN   * 4),
    totalBytes: off,
  };
})();

const arena      = new ArrayBuffer(ARENA_OFFSETS.totalBytes);
const px         = new Float32Array(arena, ARENA_OFFSETS.px,         AGENT_COUNT);
const py         = new Float32Array(arena, ARENA_OFFSETS.py,         AGENT_COUNT);
const pz         = new Float32Array(arena, ARENA_OFFSETS.pz,         AGENT_COUNT);
const vx         = new Float32Array(arena, ARENA_OFFSETS.vx,         AGENT_COUNT);
const vy         = new Float32Array(arena, ARENA_OFFSETS.vy,         AGENT_COUNT);
const vz         = new Float32Array(arena, ARENA_OFFSETS.vz,         AGENT_COUNT);
const nxArr      = new Float32Array(arena, ARENA_OFFSETS.nx,         AGENT_COUNT);
const nyArr      = new Float32Array(arena, ARENA_OFFSETS.ny,         AGENT_COUNT);
const nzArr      = new Float32Array(arena, ARENA_OFFSETS.nz,         AGENT_COUNT);
const energy     = new Float32Array(arena, ARENA_OFFSETS.energy,     AGENT_COUNT);
const cooldown   = new Float32Array(arena, ARENA_OFFSETS.cooldown,   AGENT_COUNT);
const faction    = new Uint8Array(  arena, ARENA_OFFSETS.faction,    AGENT_COUNT);
const aiState    = new Uint8Array(  arena, ARENA_OFFSETS.aiState,    AGENT_COUNT);

const gridHead   = new Int16Array(  arena, ARENA_OFFSETS.gridHead,   GRID_CELLS);
const gridNext   = new Int16Array(  arena, ARENA_OFFSETS.gridNext,   AGENT_COUNT);

const pktFrom    = new Int16Array(  arena, ARENA_OFFSETS.pktFrom,    MAX_PACKETS);
const pktTo      = new Int16Array(  arena, ARENA_OFFSETS.pktTo,      MAX_PACKETS);
const pktT       = new Float32Array(arena, ARENA_OFFSETS.pktT,       MAX_PACKETS);
const pktTTL     = new Uint8Array(  arena, ARENA_OFFSETS.pktTTL,     MAX_PACKETS);
const pktActive  = new Uint8Array(  arena, ARENA_OFFSETS.pktActive,  MAX_PACKETS);

const waveAge    = new Float32Array(arena, ARENA_OFFSETS.waveAge,    MAX_WAVES);
const waveStart  = new Float32Array(arena, ARENA_OFFSETS.waveStart,  MAX_WAVES);
const waveEnd    = new Float32Array(arena, ARENA_OFFSETS.waveEnd,    MAX_WAVES);
const waveActive = new Uint8Array(  arena, ARENA_OFFSETS.waveActive, MAX_WAVES);

const stWorld    = new Float32Array(arena, ARENA_OFFSETS.stWorld,    STATION_CNT * 3);

const dijkDist   = new Float32Array(arena, ARENA_OFFSETS.dijkDist,   AGENT_COUNT);
const dijkPrev   = new Int16Array(  arena, ARENA_OFFSETS.dijkPrev,   AGENT_COUNT);
const dijkVis    = new Uint8Array(  arena, ARENA_OFFSETS.dijkVis,    AGENT_COUNT);
const heapIdx    = new Int16Array(  arena, ARENA_OFFSETS.heapIdx,    AGENT_COUNT);
const heapPos    = new Int16Array(  arena, ARENA_OFFSETS.heapPos,    AGENT_COUNT);
const routeNodes = new Int16Array(  arena, ARENA_OFFSETS.routeNodes, MAX_ROUTE_H);

const telemFps   = new Float32Array(arena, ARENA_OFFSETS.telemFps,   TELEM_LEN);
const telemEdges = new Float32Array(arena, ARENA_OFFSETS.telemEdges, TELEM_LEN);
const telemUp    = new Float32Array(arena, ARENA_OFFSETS.telemUp,    TELEM_LEN);
const telemPkt   = new Float32Array(arena, ARENA_OFFSETS.telemPkt,   TELEM_LEN);

// -----------------------------------------------------------------------------
// 2. Post-Quantum Auth (Ring-LWE / ML-DSA-inspired) + BB84 QKD Layer
// -----------------------------------------------------------------------------
const PQC_Q = 8380417;
const PQC_N = 16;

function modQ(x) { const r = x % PQC_Q; return r < 0 ? r + PQC_Q : r; }

function polyMul(a, b) {
  const out = new Int32Array(PQC_N);
  for (let i = 0; i < PQC_N; i++) {
    for (let j = 0; j < PQC_N; j++) {
      const prod = Math.imul(a[i], b[j]);
      const k = i + j;
      if (k < PQC_N) out[k] = modQ(out[k] + prod);
      else out[k - PQC_N] = modQ(out[k - PQC_N] - prod);
    }
  }
  return out;
}

function polyAdd(a, b) {
  const out = new Int32Array(PQC_N);
  for (let i = 0; i < PQC_N; i++) out[i] = modQ(a[i] + b[i]);
  return out;
}

function polySub(a, b) {
  const out = new Int32Array(PQC_N);
  for (let i = 0; i < PQC_N; i++) out[i] = modQ(a[i] - b[i]);
  return out;
}

function centeredInfNorm(a) {
  const half = PQC_Q >> 1;
  let max = 0;
  for (let i = 0; i < PQC_N; i++) {
    const v = a[i] > half ? a[i] - PQC_Q : a[i];
    const av = Math.abs(v);
    if (av > max) max = av;
  }
  return max;
}

function hashToChallenge(msg, wPoly) {
  let h = 2166136261 >>> 0;
  for (let i = 0; i < msg.length; i++) {
    h ^= msg.charCodeAt(i);
    h = Math.imul(h, 16777619) >>> 0;
  }
  for (let i = 0; i < PQC_N; i++) {
    h ^= wPoly[i] & 0xff;
    h = Math.imul(h, 16777619) >>> 0;
  }
  const c = new Int32Array(PQC_N);
  let placed = 0;
  while (placed < 4) {
    h = (Math.imul(h, 1664525) + 1013904223) >>> 0;
    const idx = h % PQC_N;
    if (c[idx] === 0) { c[idx] = (h & 0x100) ? 1 : -1; placed++; }
  }
  return c;
}

function smallPoly(bound, seedRef) {
  const p = new Int32Array(PQC_N);
  for (let i = 0; i < PQC_N; i++) {
    seedRef.s = (Math.imul(seedRef.s, 1664525) + 1013904223) >>> 0;
    p[i] = modQ((seedRef.s % (2 * bound + 1)) - bound);
  }
  return p;
}

function pqcKeyGen(seed = 2026) {
  const rng = { s: seed >>> 0 };
  const A = new Int32Array(PQC_N);
  for (let i = 0; i < PQC_N; i++) {
    rng.s = (Math.imul(rng.s, 1664525) + 1013904223) >>> 0;
    A[i] = rng.s % PQC_Q;
  }
  const s1 = smallPoly(2, rng);
  const s2 = smallPoly(2, rng);
  const t = polyAdd(polyMul(A, s1), s2);
  return { pk: { A, t }, sk: { A, s1, s2, t } };
}

function pqcSign(sk, message, maxAttempts = 64) {
  const gamma1 = 1024;
  const beta = 8;
  const rng = { s: (message.length * 2654435761) >>> 0 };
  for (let attempt = 0; attempt < maxAttempts; attempt++) {
    const y = smallPoly(gamma1, rng);
    const w = polyMul(sk.A, y);
    const c = hashToChallenge(message, w);
    const z = polyAdd(y, polyMul(c, sk.s1));
    if (centeredInfNorm(z) < gamma1 - beta) {
      return { ok: true, c, z, w, attempts: attempt + 1 };
    }
  }
  return { ok: false, error: 'Signing aborted: norm bound exceeded' };
}

function pqcVerify(pk, message, sig) {
  if (!sig || !sig.ok) return false;
  if (centeredInfNorm(sig.z) >= 1024 - 8) return false;
  const wPrime = polySub(polyMul(pk.A, sig.z), polyMul(sig.c, pk.t));
  const cCheck = hashToChallenge(message, sig.w);
  for (let i = 0; i < PQC_N; i++) if (cCheck[i] !== sig.c[i]) return false;
  return centeredInfNorm(polySub(sig.w, wPrime)) <= 8;
}

function runBB84QKD(numQubits = 256, evePresent = false, seed = 42) {
  let s = seed >>> 0;
  const nextBit = () => {
    s = (Math.imul(s, 1664525) + 1013904223) >>> 0;
    return (s >>> 31) & 1;
  };
  const siftedAlice = [];
  const siftedBob = [];
  for (let i = 0; i < numQubits; i++) {
    const aBit = nextBit(), aBasis = nextBit();
    let tx = aBit;
    if (evePresent) {
      const eBasis = nextBit();
      if (eBasis !== aBasis) tx = nextBit();
    }
    const bBasis = nextBit();
    const bBit = (bBasis === aBasis) ? tx : nextBit();
    if (aBasis === bBasis) { siftedAlice.push(aBit); siftedBob.push(bBit); }
  }
  const sampleSize = Math.max(1, Math.floor(siftedAlice.length * 0.25));
  let errors = 0;
  for (let i = 0; i < sampleSize; i++) if (siftedAlice[i] !== siftedBob[i]) errors++;
  const qber = errors / sampleSize;
  const secure = qber <= 0.11;
  return {
    secure,
    qber: Number(qber.toFixed(4)),
    siftedBits: siftedAlice.length,
    finalKeyBits: secure ? siftedAlice.length - sampleSize : 0,
    keyPreview: secure ? siftedAlice.slice(sampleSize, sampleSize + 16).join('') : null,
  };
}

const pqcKeys = pqcKeyGen(2026);
let lastRouteAttestation = null;

// -----------------------------------------------------------------------------
// 3. Pure Spatial & LOS Kernels + Zero-GC Binary Min-Heap
// -----------------------------------------------------------------------------
function hasLineOfSight(ax, ay, az, bx, by, bz, minRadiusSq) {
  const abx = bx - ax, aby = by - ay, abz = bz - az;
  const dd = abx * abx + aby * aby + abz * abz;
  const inv = 1.0 / (dd > 1e-6 ? dd : 1e-6);
  let t = -(ax * abx + ay * aby + az * abz) * inv;
  t = t < 0.0 ? 0.0 : (t > 1.0 ? 1.0 : t);
  const cx = ax + abx * t, cy = ay + aby * t, cz = az + abz * t;
  return (cx * cx + cy * cy + cz * cz) >= minRadiusSq;
}

function getCellIndex(x, y, z) {
  let cx = Math.floor(x * INV_CELL) + GRID_OFFSET;
  let cy = Math.floor(y * INV_CELL) + GRID_OFFSET;
  let cz = Math.floor(z * INV_CELL) + GRID_OFFSET;
  cx = cx < 0 ? 0 : (cx >= GRID_DIM ? GRID_DIM - 1 : cx);
  cy = cy < 0 ? 0 : (cy >= GRID_DIM ? GRID_DIM - 1 : cy);
  cz = cz < 0 ? 0 : (cz >= GRID_DIM ? GRID_DIM - 1 : cz);
  return cx + cy * GRID_DIM + cz * (GRID_DIM * GRID_DIM);
}

function spawnPacket(src, dst, ttl) {
  for (let p = 0; p < MAX_PACKETS; p++) {
    if (pktActive[p] === 0) {
      pktActive[p] = 1;
      pktFrom[p] = src;
      pktTo[p] = dst;
      pktT[p] = 0.0;
      pktTTL[p] = ttl;
      return true;
    }
  }
  return false;
}

let heapSize = 0;
function heapSwap(i, j) {
  const a = heapIdx[i], b = heapIdx[j];
  heapIdx[i] = b; heapIdx[j] = a;
  heapPos[b] = i; heapPos[a] = j;
}
function heapSiftUp(i) {
  while (i > 0) {
    const p = (i - 1) >> 1;
    if (dijkDist[heapIdx[i]] < dijkDist[heapIdx[p]]) { heapSwap(i, p); i = p; }
    else break;
  }
}
function heapSiftDown(i) {
  for (;;) {
    let best = i;
    const l = (i << 1) + 1, r = l + 1;
    if (l < heapSize && dijkDist[heapIdx[l]] < dijkDist[heapIdx[best]]) best = l;
    if (r < heapSize && dijkDist[heapIdx[r]] < dijkDist[heapIdx[best]]) best = r;
    if (best !== i) { heapSwap(i, best); i = best; }
    else break;
  }
}
function heapPushOrDecrease(node) {
  const pos = heapPos[node];
  if (pos === -1) {
    const i = heapSize++;
    heapIdx[i] = node;
    heapPos[node] = i;
    heapSiftUp(i);
  } else {
    heapSiftUp(pos);
  }
}
function heapPop() {
  const top = heapIdx[0];
  heapPos[top] = -1;
  heapSize--;
  if (heapSize > 0) {
    const last = heapIdx[heapSize];
    heapIdx[0] = last;
    heapPos[last] = 0;
    heapSiftDown(0);
  }
  return top;
}

// -----------------------------------------------------------------------------
// 4. QUBO Router & Rotated Surface-Code QEC Simulator
// -----------------------------------------------------------------------------
function solveMiniQUBO(lambdaFlow = 25.0) {
  const nodes = [
    [ 2.01, 0.00, 0.00], [ 1.60, 1.60, 0.00], [ 0.00, 2.61, 0.00],
    [-1.60, 1.60, 0.00], [-2.01, 0.00, 0.00],
  ];
  const edges = [];
  const weights = [];
  for (let u = 0; u < nodes.length; u++) {
    for (let v = 0; v < nodes.length; v++) {
      if (u === v) continue;
      const dx = nodes[v][0] - nodes[u][0], dy = nodes[v][1] - nodes[u][1], dz = nodes[v][2] - nodes[u][2];
      const d = Math.hypot(dx, dy, dz);
      if (d <= 2.5 && hasLineOfSight(nodes[u][0], nodes[u][1], nodes[u][2], nodes[v][0], nodes[v][1], nodes[v][2], LOS_MIN_R_SQ)) {
        edges.push([u, v]); weights.push(d);
      }
    }
  }
  const m = edges.length;
  const Q = new Map();
  const addQ = (i, j, val) => { const k = i <= j ? `${i},${j}` : `${j},${i}`; Q.set(k, (Q.get(k) || 0) + val); };
  for (let i = 0; i < m; i++) addQ(i, i, weights[i]);
  for (let v = 0; v < nodes.length; v++) {
    const bv = v === 0 ? 1 : (v === 4 ? -1 : 0);
    const terms = [];
    for (let i = 0; i < m; i++) {
      if (edges[i][0] === v) terms.push([i, 1]);
      else if (edges[i][1] === v) terms.push([i, -1]);
    }
    for (let a = 0; a < terms.length; a++) {
      const [i, ci] = terms[a];
      addQ(i, i, lambdaFlow * (ci * ci - 2 * bv * ci));
      for (let b = a + 1; b < terms.length; b++) addQ(i, terms[b][0], lambdaFlow * 2 * ci * terms[b][1]);
    }
  }
  const totalStates = 1 << m;
  let bestE = Infinity, bestMask = 0;
  for (let mask = 0; mask < totalStates; mask++) {
    let e = 0;
    for (const [k, val] of Q.entries()) {
      const [i, j] = k.split(',').map(Number);
      if (((mask >>> i) & 1) && ((mask >>> j) & 1)) e += val;
    }
    if (e < bestE) { bestE = e; bestMask = mask; }
  }
  const chosen = [];
  for (let i = 0; i < m; i++) if ((bestMask >>> i) & 1) chosen.push(edges[i]);
  return { ok: true, losEdges: m, optimalEnergy: Number(bestE.toFixed(4)), selectedEdges: chosen };
}

function runSurfaceCodeTrials(distance = 3, p = 0.03, trials = 1000, seed = 2026) {
  if (!Number.isInteger(distance) || distance < 3 || distance % 2 === 0) {
    return { ok: false, error: 'distance must be odd integer >= 3' };
  }
  let s = seed >>> 0;
  const rand = () => { s = (Math.imul(s, 1664525) + 1013904223) >>> 0; return s / 4294967296; };
  let failures = 0;
  const zErr = Array.from({ length: distance }, () => new Uint8Array(distance));
  for (let tr = 0; tr < trials; tr++) {
    for (let r = 0; r < distance; r++) zErr[r].fill(0);
    for (let r = 0; r < distance; r++) {
      for (let c = 0; c < distance; c++) if (rand() < p) zErr[r][c] ^= 1;
    }
    const defects = [];
    for (let r = 0; r < distance - 1; r++) {
      for (let c = 0; c < distance - 1; c++) {
        if ((zErr[r][c] ^ zErr[r + 1][c] ^ zErr[r][c + 1] ^ zErr[r + 1][c + 1]) === 1) defects.push([r, c]);
      }
    }
    while (defects.length >= 2) {
      const a = defects.shift();
      let bi = 0, bd = Math.abs(a[0] - defects[0][0]) + Math.abs(a[1] - defects[0][1]);
      for (let i = 1; i < defects.length; i++) {
        const d = Math.abs(a[0] - defects[i][0]) + Math.abs(a[1] - defects[i][1]);
        if (d < bd) { bd = d; bi = i; }
      }
      const b = defects.splice(bi, 1)[0];
      let [r, c] = a;
      while (r !== b[0]) { r += b[0] > r ? 1 : -1; zErr[Math.min(r, distance - 1)][c] ^= 1; }
      while (c !== b[1]) { c += b[1] > c ? 1 : -1; zErr[r][Math.min(c, distance - 1)] ^= 1; }
    }
    if (defects.length === 1) {
      const [r, c] = defects[0];
      if (r < (distance - 1) - r) { for (let rr = r; rr >= 0; rr--) zErr[rr][c] ^= 1; }
      else { for (let rr = r + 1; rr < distance; rr++) zErr[rr][c] ^= 1; }
    }
    let parity = 0;
    for (let c = 0; c < distance; c++) parity ^= zErr[0][c];
    if (parity === 1) failures++;
  }
  return { ok: true, distance, pPhysical: p, trials, logicalErrorRate: Number((failures / trials).toFixed(4)) };
}

// -----------------------------------------------------------------------------
// 5. Host WebSocket Telemetry Bridge (ws://127.0.0.1:8890)
// -----------------------------------------------------------------------------
const hostTelem = { online: false, cpu: 0.25, ram: 0.35, kvmActive: false, backoffMs: 1000 };

function connectTelemetryWS() {
  if (typeof WebSocket === 'undefined') return;
  try {
    const ws = new WebSocket(WS_TELEM_URL);
    ws.onopen = () => { hostTelem.online = true; hostTelem.backoffMs = 1000; };
    ws.onmessage = (ev) => {
      try {
        const d = JSON.parse(ev.data);
        if (Number.isFinite(d.cpu_ratio)) hostTelem.cpu = Math.max(0, Math.min(1, d.cpu_ratio));
        if (Number.isFinite(d.ram_ratio)) hostTelem.ram = Math.max(0, Math.min(1, d.ram_ratio));
        if (typeof d.kvm_active === 'boolean') hostTelem.kvmActive = d.kvm_active;
      } catch { /* ignore malformed frame */ }
    };
    ws.onerror = () => { hostTelem.online = false; };
    ws.onclose = () => {
      hostTelem.online = false;
      const wait = hostTelem.backoffMs;
      hostTelem.backoffMs = Math.min(30000, wait * 2);
      setTimeout(connectTelemetryWS, wait);
    };
  } catch { hostTelem.online = false; }
}
connectTelemetryWS();

// -----------------------------------------------------------------------------
// 6. Binary Snapshot Persistence (Base64-encoded ArrayBuffer Arena)
// -----------------------------------------------------------------------------
function bufferToBase64(buf) {
  const bytes = new Uint8Array(buf);
  let binary = '';
  const chunk = 0x8000;
  for (let i = 0; i < bytes.length; i += chunk) {
    binary += String.fromCharCode.apply(null, bytes.subarray(i, i + chunk));
  }
  return btoa(binary);
}

function base64ToBuffer(b64, targetBuf) {
  const binary = atob(b64);
  if (binary.length !== targetBuf.byteLength) return false;
  const view = new Uint8Array(targetBuf);
  for (let i = 0; i < binary.length; i++) view[i] = binary.charCodeAt(i);
  return true;
}

let commandMode = 'PATROL';
let targetStationIdx = 0;
let routeSrcStation = -1;
let routeDstStation = -1;
let routeLen = 0;
let selectedType = 'NONE';
let selectedIndex = -1;
let currentSimTime = 0.0;
let hopsDeliveredTotal = 0;
let sessionsCount = 1;
let telemCursor = 0;
let telemCount = 0;
let pendingSurge = false;
let lastT = 0.0;
let pulseTimer = 0.0;
let saveTimer = 0.0;
let rerouteTimer = 0.0;
let tleLoadedCount = 0;

function saveBinaryState() {
  try {
    if (typeof localStorage === 'undefined') return false;
    localStorage.setItem(STORAGE_KEY_BIN, bufferToBase64(arena));
    localStorage.setItem(STORAGE_KEY_META, JSON.stringify({
      version: '10.0',
      arenaBytes: ARENA_OFFSETS.totalBytes,
      commandMode, targetStationIdx, routeSrcStation, routeDstStation,
      currentSimTime, hopsDeliveredTotal, sessionsCount,
      factionSpeeds: [FACTIONS[0].speed, FACTIONS[1].speed, FACTIONS[2].speed],
    }));
    return true;
  } catch (err) {
    console.warn('Sovereign Swarm v10: binary save failed', err);
    return false;
  }
}

function loadBinaryState() {
  try {
    if (typeof localStorage === 'undefined') return false;
    const rawMeta = localStorage.getItem(STORAGE_KEY_META);
    const rawBin  = localStorage.getItem(STORAGE_KEY_BIN);
    if (!rawMeta || !rawBin) return false;
    const meta = JSON.parse(rawMeta);
    if (!meta || meta.version !== '10.0' || meta.arenaBytes !== ARENA_OFFSETS.totalBytes) return false;
    if (!base64ToBuffer(rawBin, arena)) return false;
    commandMode = meta.commandMode || 'PATROL';
    targetStationIdx = (Number.isInteger(meta.targetStationIdx) && meta.targetStationIdx >= 0 && meta.targetStationIdx < STATION_CNT) ? meta.targetStationIdx : 0;
    routeSrcStation = Number.isInteger(meta.routeSrcStation) ? meta.routeSrcStation : -1;
    routeDstStation = Number.isInteger(meta.routeDstStation) ? meta.routeDstStation : -1;
    currentSimTime = Number.isFinite(meta.currentSimTime) ? meta.currentSimTime : 0.0;
    hopsDeliveredTotal = Number.isInteger(meta.hopsDeliveredTotal) ? meta.hopsDeliveredTotal : 0;
    sessionsCount = (Number.isInteger(meta.sessionsCount) ? meta.sessionsCount : 0) + 1;
    if (Array.isArray(meta.factionSpeeds) && meta.factionSpeeds.length === FACTION_CNT) {
      for (let f = 0; f < FACTION_CNT; f++) {
        const s = meta.factionSpeeds[f];
        if (Number.isFinite(s) && s >= 0.1 && s <= 8.0) FACTIONS[f].speed = s;
      }
    }
    return true;
  } catch { return false; }
}

// -----------------------------------------------------------------------------
// 7. Static Data, Offline-First Textures + Local TLE Seeder
// -----------------------------------------------------------------------------
const STATIONS = [
  { name: 'Port Moresby',  lat:  -9.4438, lon:  147.1803 },
  { name: 'Tokyo',         lat:  35.6762, lon:  139.6503 },
  { name: 'Sydney',        lat: -33.8688, lon:  151.2093 },
  { name: 'Singapore',     lat:   1.3521, lon:  103.8198 },
  { name: 'London',        lat:  51.5072, lon:   -0.1276 },
  { name: 'Frankfurt',     lat:  50.1109, lon:    8.6821 },
  { name: 'New York',      lat:  40.7128, lon:  -74.0060 },
  { name: 'San Francisco', lat:  37.7749, lon: -122.4194 },
  { name: 'Sao Paulo',     lat: -23.5505, lon:  -46.6333 },
  { name: 'Nairobi',       lat:  -1.2921, lon:   36.8219 },
  { name: 'Cape Town',     lat: -33.9249, lon:   18.4241 },
  { name: 'Reykjavik',     lat:  64.1466, lon:  -21.9426 },
];

const FACTIONS = [
  { name: 'RECON',  shell: 'LEO', color: new THREE.Color(0xfbbf24), targetRadius: EARTH_RADIUS + 0.36, speed: 1.85, inclination: 1.42 },
  { name: 'RELAY',  shell: 'MEO', color: new THREE.Color(0x38bdf8), targetRadius: EARTH_RADIUS + 0.96, speed: 1.32, inclination: 0.92 },
  { name: 'WARDEN', shell: 'GEO', color: new THREE.Color(0xa78bfa), targetRadius: EARTH_RADIUS + 1.68, speed: 0.92, inclination: 0.14 },
];

function latLonToVec3(lat, lon, r) {
  const phi = (90 - lat) * (Math.PI / 180);
  const theta = (lon + 180) * (Math.PI / 180);
  return new THREE.Vector3(-r * Math.sin(phi) * Math.cos(theta), r * Math.cos(phi), r * Math.sin(phi) * Math.sin(theta));
}

const stationLocal = STATIONS.map((s) => latLonToVec3(s.lat, s.lon, EARTH_RADIUS * 1.008));

const texLoader = new THREE.TextureLoader();
texLoader.setCrossOrigin('anonymous');

function loadTextureWithFallback(localPath, cdnUrl) {
  const tex = texLoader.load(
    localPath,
    undefined,
    undefined,
    () => { texLoader.load(cdnUrl, (fallback) => { tex.image = fallback.image; tex.needsUpdate = true; }); }
  );
  return tex;
}

const CDN_BASE      = 'https://threejs.org/examples/textures/planets/';
const earthDayMap   = loadTextureWithFallback('textures/earth_atmos_2048.jpg',    CDN_BASE + 'earth_atmos_2048.jpg');
const earthNightMap = loadTextureWithFallback('textures/earth_lights_2048.png',   CDN_BASE + 'earth_lights_2048.png');
const earthSpecMap  = loadTextureWithFallback('textures/earth_specular_2048.jpg', CDN_BASE + 'earth_specular_2048.jpg');
const cloudsMap     = loadTextureWithFallback('textures/earth_clouds_1024.png',   CDN_BASE + 'earth_clouds_1024.png');

const sunDir = new THREE.Vector3(1, 0.32, 0.65).normalize();
const sunOrb = new THREE.Mesh(
  new THREE.SphereGeometry(0.45, 24, 24),
  new THREE.MeshBasicMaterial({ color: 0xfff3c4, transparent: true, opacity: 0.95 })
);
scene.add(sunOrb);

const earthMesh = new THREE.Mesh(
  new THREE.SphereGeometry(EARTH_RADIUS, 72, 48),
  new THREE.ShaderMaterial({
    uniforms: {
      uDayMap: { value: earthDayMap }, uNightMap: { value: earthNightMap },
      uSpecMap: { value: earthSpecMap }, uSunDir: { value: sunDir },
      uTime: { value: 0 }, uRam: { value: 0.35 },
    },
    vertexShader: `varying vec2 vUv; varying vec3 vN; varying vec3 vW; void main(){ vUv=uv; vec4 wp=modelMatrix*vec4(position,1.0); vW=wp.xyz; vN=normalize(mat3(modelMatrix)*normal); gl_Position=projectionMatrix*viewMatrix*wp; }`,
    fragmentShader: `uniform sampler2D uDayMap, uNightMap, uSpecMap; uniform vec3 uSunDir; uniform float uTime, uRam; varying vec2 vUv; varying vec3 vN; varying vec3 vW; void main(){ vec3 N=normalize(vN), L=normalize(uSunDir), V=normalize(cameraPosition-vW); float ndl=dot(N,L); float day=smoothstep(-0.18,0.25,ndl); vec3 dc=texture2D(uDayMap,vUv).rgb, nl=texture2D(uNightMap,vUv).rgb; float sm=texture2D(uSpecMap,vUv).r; float sp=pow(max(dot(N,normalize(L+V)),0.0),56.0)*sm*day*0.92; float rim=pow(1.0-max(dot(N,V),0.0),3.0); vec3 aura=vec3(0.18,0.85,1.0)*rim*(0.2+0.65*uRam); vec3 nb=dc*vec3(0.05,0.10,0.24)+vec3(0.008,0.02,0.06)+nl*vec3(1.25,0.92,0.52)*1.85; float tw=exp(-pow(ndl*7.0,2.0)); vec3 col=mix(nb,dc*(0.34+0.92*max(ndl,0.0)),day)+vec3(sp)+vec3(1.0,0.36,0.12)*tw*0.48+aura; gl_FragColor=vec4(col,1.0); }`,
  })
);
scene.add(earthMesh);

const cloudMesh = new THREE.Mesh(
  new THREE.SphereGeometry(EARTH_RADIUS * 1.018, 64, 48),
  new THREE.MeshLambertMaterial({ map: cloudsMap, transparent: true, opacity: 0.36, depthWrite: false })
);
scene.add(cloudMesh);

const stationGeo = new THREE.BufferGeometry();
const stationArr = new Float32Array(STATION_CNT * 3);
stationLocal.forEach((v, i) => { stationArr[i * 3] = v.x; stationArr[i * 3 + 1] = v.y; stationArr[i * 3 + 2] = v.z; });
stationGeo.setAttribute('position', new THREE.BufferAttribute(stationArr, 3));
const stationMat = new THREE.PointsMaterial({ color: 0xffd166, size: 0.16, transparent: true, opacity: 0.98, depthWrite: false });
const stationPoints = new THREE.Points(stationGeo, stationMat);
earthMesh.add(stationPoints);

const waveGeo = new THREE.TorusGeometry(1.0, 0.018, 12, 96);
const waveMeshes = new Array(MAX_WAVES);
for (let w = 0; w < MAX_WAVES; w++) {
  const m = new THREE.Mesh(waveGeo, new THREE.MeshBasicMaterial({
    color: 0x38bdf8, transparent: true, opacity: 0, depthWrite: false, blending: THREE.AdditiveBlending,
  }));
  m.visible = false;
  scene.add(m);
  waveMeshes[w] = m;
}

function triggerShockwave(colorHex, tiltX, startScale, endScale) {
  for (let w = 0; w < MAX_WAVES; w++) {
    if (waveActive[w] === 0) {
      waveActive[w] = 1; waveAge[w] = 0.0; waveStart[w] = startScale; waveEnd[w] = endScale;
      waveMeshes[w].material.color.setHex(colorHex);
      waveMeshes[w].rotation.set(tiltX, Math.random() * Math.PI, Math.random() * 0.4);
      waveMeshes[w].scale.setScalar(startScale);
      waveMeshes[w].visible = true;
      return;
    }
  }
}

const pointPos  = new Float32Array(AGENT_COUNT * 3);
const pointCol  = new Float32Array(AGENT_COUNT * 3);
const trailPos  = new Float32Array(AGENT_COUNT * 6);
const trailCol  = new Float32Array(AGENT_COUNT * 6);
const linePos   = new Float32Array(MAX_EDGES   * 6);
const lineCol   = new Float32Array(MAX_EDGES   * 6);
const uplinkPos = new Float32Array(MAX_UPLINKS * 6);
const uplinkCol = new Float32Array(MAX_UPLINKS * 6);
const pktPos    = new Float32Array(MAX_PACKETS * 3);
const pktArcPos = new Float32Array(MAX_PACKETS * 6);
const routePos  = new Float32Array((MAX_ROUTE_H + 2) * 6);
const conePos   = new Float32Array(MAX_CONES * 6);

const agentGeo  = new THREE.BufferGeometry().setAttribute('position', new THREE.BufferAttribute(pointPos, 3)).setAttribute('color', new THREE.BufferAttribute(pointCol, 3));
const trailGeo  = new THREE.BufferGeometry().setAttribute('position', new THREE.BufferAttribute(trailPos, 3)).setAttribute('color', new THREE.BufferAttribute(trailCol, 3));
const lineGeo   = new THREE.BufferGeometry().setAttribute('position', new THREE.BufferAttribute(linePos, 3)).setAttribute('color', new THREE.BufferAttribute(lineCol, 3));
const uplinkGeo = new THREE.BufferGeometry().setAttribute('position', new THREE.BufferAttribute(uplinkPos, 3)).setAttribute('color', new THREE.BufferAttribute(uplinkCol, 3));
const pktGeo    = new THREE.BufferGeometry().setAttribute('position', new THREE.BufferAttribute(pktPos, 3));
const pktArcGeo = new THREE.BufferGeometry().setAttribute('position', new THREE.BufferAttribute(pktArcPos, 3));
const routeGeo  = new THREE.BufferGeometry().setAttribute('position', new THREE.BufferAttribute(routePos, 3));
const coneGeo   = new THREE.BufferGeometry().setAttribute('position', new THREE.BufferAttribute(conePos, 3));

const agentPoints = new THREE.Points(agentGeo, new THREE.PointsMaterial({ size: 0.155, vertexColors: true, transparent: true, opacity: 0.98, depthWrite: false, blending: THREE.AdditiveBlending }));
scene.add(agentPoints);
scene.add(new THREE.LineSegments(trailGeo,  new THREE.LineBasicMaterial({ vertexColors: true, transparent: true, opacity: 0.68, depthWrite: false, blending: THREE.AdditiveBlending })));
scene.add(new THREE.LineSegments(lineGeo,   new THREE.LineBasicMaterial({ vertexColors: true, transparent: true, opacity: 0.42, depthWrite: false, blending: THREE.AdditiveBlending })));
scene.add(new THREE.LineSegments(uplinkGeo, new THREE.LineBasicMaterial({ vertexColors: true, transparent: true, opacity: 0.92, depthWrite: false, blending: THREE.AdditiveBlending })));
scene.add(new THREE.Points(pktGeo,          new THREE.PointsMaterial({ color: 0xffffff, size: 0.22, transparent: true, opacity: 1.0, depthWrite: false, blending: THREE.AdditiveBlending })));
scene.add(new THREE.LineSegments(pktArcGeo, new THREE.LineBasicMaterial({ color: 0x7dd3fc, transparent: true, opacity: 0.9, depthWrite: false, blending: THREE.AdditiveBlending })));
scene.add(new THREE.LineSegments(routeGeo,  new THREE.LineBasicMaterial({ color: 0x34d399, transparent: true, opacity: 0.98, depthWrite: false, blending: THREE.AdditiveBlending })));
scene.add(new THREE.LineSegments(coneGeo,   new THREE.LineBasicMaterial({ color: 0xfbbf24, transparent: true, opacity: 0.36, depthWrite: false, blending: THREE.AdditiveBlending })));

// -----------------------------------------------------------------------------
// 8. Agent Init (Keplerian Planes) + Local TLE Seeder (data/stations.tle)
// -----------------------------------------------------------------------------
function initFreshAgents() {
  for (let i = 0; i < AGENT_COUNT; i++) {
    const f = i % FACTION_CNT;
    faction[i] = f;
    aiState[i] = 0;
    const spec = FACTIONS[f];
    const raan = ((i / FACTION_CNT) * 0.5235987756) % (Math.PI * 2.0);
    const inc  = spec.inclination + ((i % 5) - 2) * 0.04;
    const nX =  Math.sin(inc) * Math.sin(raan);
    const nY =  Math.cos(inc);
    const nZ = -Math.sin(inc) * Math.cos(raan);
    const nLen = Math.hypot(nX, nY, nZ) || 1.0;
    nxArr[i] = nX / nLen; nyArr[i] = nY / nLen; nzArr[i] = nZ / nLen;

    const upX = Math.abs(nyArr[i]) < 0.9 ? 0.0 : 1.0;
    const upY = Math.abs(nyArr[i]) < 0.9 ? 1.0 : 0.0;
    let ux = upY * nzArr[i], uy = -upX * nzArr[i], uz = upX * nyArr[i] - upY * nxArr[i];
    const uLen = Math.hypot(ux, uy, uz) || 1.0;
    ux /= uLen; uy /= uLen; uz /= uLen;
    const wx = nyArr[i] * uz - nzArr[i] * uy;
    const wy = nzArr[i] * ux - nxArr[i] * uz;
    const wz = nxArr[i] * uy - nyArr[i] * ux;

    const theta = Math.random() * Math.PI * 2.0;
    const ct = Math.cos(theta), st = Math.sin(theta);
    const r = spec.targetRadius * (0.95 + Math.random() * 0.1);
    px[i] = r * (ct * ux + st * wx); py[i] = r * (ct * uy + st * wy); pz[i] = r * (ct * uz + st * wz);
    vx[i] = spec.speed * (-st * ux + ct * wx); vy[i] = spec.speed * (-st * uy + ct * wy); vz[i] = spec.speed * (-st * uz + ct * wz);
    energy[i] = 0.0; cooldown[i] = 0.0;
  }
}

async function seedFromLocalTLE() {
  try {
    const res = await fetch('data/stations.tle');
    if (!res.ok) return;
    const lines = (await res.text()).split(/\r?\n/).map((l) => l.trim()).filter(Boolean);
    const parsed = [];
    for (let i = 0; i + 1 < lines.length; i++) {
      if (lines[i].startsWith('2 ')) {
        const incDeg  = parseFloat(lines[i].slice(8, 16));
        const raanDeg = parseFloat(lines[i].slice(17, 25));
        if (Number.isFinite(incDeg) && Number.isFinite(raanDeg)) {
          parsed.push({ inc: incDeg * (Math.PI / 180), raan: raanDeg * (Math.PI / 180) });
        }
      }
    }
    if (parsed.length === 0) return;
    tleLoadedCount = parsed.length;
    for (let i = 0; i < AGENT_COUNT; i++) {
      if (faction[i] !== 0) continue; // Apply real LEO station inclinations to RECON shell
      const t = parsed[i % parsed.length];
      const nX =  Math.sin(t.inc) * Math.sin(t.raan);
      const nY =  Math.cos(t.inc);
      const nZ = -Math.sin(t.inc) * Math.cos(t.raan);
      const nLen = Math.hypot(nX, nY, nZ) || 1.0;
      nxArr[i] = nX / nLen; nyArr[i] = nY / nLen; nzArr[i] = nZ / nLen;
    }
  } catch { /* offline fallback: keep synthetic planes */ }
}

if (!loadBinaryState()) initFreshAgents();
seedFromLocalTLE();

// -----------------------------------------------------------------------------
// 9. Zero-GC Binary-Heap Dijkstra Routing + Auto-Reroute Watch
// -----------------------------------------------------------------------------
function findNearestOverheadAgent(stationIdx) {
  const si = stationIdx * 3;
  const sx = stWorld[si], sy = stWorld[si + 1], sz = stWorld[si + 2];
  const invLen = 1.0 / (Math.hypot(sx, sy, sz) || 1.0);
  const snx = sx * invLen, sny = sy * invLen, snz = sz * invLen;
  let best = -1, bestDistSq = 1e9;
  for (let i = 0; i < AGENT_COUNT; i++) {
    const dx = px[i] - sx, dy = py[i] - sy, dz = pz[i] - sz;
    if (dx * snx + dy * sny + dz * snz <= 0.0) continue;
    const dSq = dx * dx + dy * dy + dz * dz;
    if (dSq < bestDistSq) { bestDistSq = dSq; best = i; }
  }
  return best;
}

function computeDijkstraRoute(srcStationIdx, dstStationIdx, waveColor = 0x34d399) {
  routeLen = 0;
  routeSrcStation = srcStationIdx;
  routeDstStation = dstStationIdx;
  const startAgent = findNearestOverheadAgent(srcStationIdx);
  const endAgent   = findNearestOverheadAgent(dstStationIdx);
  if (startAgent < 0 || endAgent < 0) {
    return { ok: false, error: 'No overhead satellite with line-of-sight for station pair' };
  }

  dijkDist.fill(1e9);
  dijkPrev.fill(-1);
  dijkVis.fill(0);
  heapPos.fill(-1);
  heapSize = 0;

  dijkDist[startAgent] = 0.0;
  heapPushOrDecrease(startAgent);

  while (heapSize > 0) {
    const u = heapPop();
    if (u === endAgent) break;
    if (dijkVis[u] === 1) continue;
    dijkVis[u] = 1;

    const ux = px[u], uy = py[u], uz = pz[u];
    const baseD = dijkDist[u];
    for (let v = 0; v < AGENT_COUNT; v++) {
      if (dijkVis[v] === 1) continue;
      const dx = px[v] - ux, dy = py[v] - uy, dz = pz[v] - uz;
      const dSq = dx * dx + dy * dy + dz * dz;
      if (dSq > ROUTE_HOP_SQ) continue;
      if (!hasLineOfSight(ux, uy, uz, px[v], py[v], pz[v], LOS_MIN_R_SQ)) continue;
      const alt = baseD + Math.sqrt(dSq);
      if (alt < dijkDist[v]) { dijkDist[v] = alt; dijkPrev[v] = u; heapPushOrDecrease(v); }
    }
  }

  if (dijkPrev[endAgent] === -1 && endAgent !== startAgent) {
    return { ok: false, error: 'No unobstructed multi-hop orbital path found' };
  }

  let count = 0;
  let cur = endAgent;
  while (cur !== -1 && count < MAX_ROUTE_H) {
    routeNodes[count++] = cur;
    if (cur === startAgent) break;
    cur = dijkPrev[cur];
  }
  for (let l = 0, r = count - 1; l < r; l++, r--) {
    const tmp = routeNodes[l]; routeNodes[l] = routeNodes[r]; routeNodes[r] = tmp;
  }
  routeLen = count;

  const hopsArr = [];
  for (let k = 0; k < routeLen; k++) {
    const a = routeNodes[k];
    hopsArr.push(a);
    energy[a] = 1.0; cooldown[a] = 0.0;
    if (k + 1 < routeLen) spawnPacket(a, routeNodes[k + 1], 8);
  }

  const msg = JSON.stringify({ src: STATIONS[srcStationIdx].name, dst: STATIONS[dstStationIdx].name, hops: hopsArr });
  const sig = pqcSign(pqcKeys.sk, msg);
  const pqcValid = pqcVerify(pqcKeys.pk, msg, sig);
  lastRouteAttestation = { pqcValid, attempts: sig.attempts || 0, hops: routeLen };
  triggerShockwave(waveColor, Math.PI * 0.5, 1.7, 4.4);
  return {
    ok: true,
    src: STATIONS[srcStationIdx].name,
    dst: STATIONS[dstStationIdx].name,
    hops: routeLen,
    totalDistance: Number(dijkDist[endAgent].toFixed(3)),
    pqcSignatureValid: pqcValid,
    pqcSigningAttempts: sig.attempts || 0,
  };
}

// -----------------------------------------------------------------------------
// 10. Raycast Selection & Frozen Pinhole Bridge
// -----------------------------------------------------------------------------
const raycaster = new THREE.Raycaster();
raycaster.params.Points.threshold = 0.22;
const pointerNDC = new THREE.Vector2();

function handleViewportClick(ev) {
  const rect = ev.target && ev.target.getBoundingClientRect ? ev.target.getBoundingClientRect() : null;
  if (!rect || typeof camera === 'undefined') return;
  pointerNDC.x = ((ev.clientX - rect.left) / rect.width) * 2 - 1;
  pointerNDC.y = -((ev.clientY - rect.top) / rect.height) * 2 + 1;
  raycaster.setFromCamera(pointerNDC, camera);
  const stHits = raycaster.intersectObject(stationPoints, false);
  if (stHits.length > 0 && typeof stHits[0].index === 'number') {
    selectedType = 'STATION'; selectedIndex = stHits[0].index;
    targetStationIdx = selectedIndex; commandMode = 'SCAN'; aiState.fill(1);
    triggerShockwave(0xfbbf24, Math.PI * 0.5, 1.7, 3.6);
    return;
  }
  const agHits = raycaster.intersectObject(agentPoints, false);
  if (agHits.length > 0 && typeof agHits[0].index === 'number') {
    selectedType = 'AGENT'; selectedIndex = agHits[0].index; energy[selectedIndex] = 1.0;
  }
}

if (typeof window !== 'undefined') {
  window.addEventListener('pointerdown', handleViewportClick);
  window.addEventListener('beforeunload', () => saveBinaryState());
  document.addEventListener('visibilitychange', () => { if (document.visibilityState === 'hidden') saveBinaryState(); });
}

window.SOVEREIGN_SWARM = Object.freeze({
  controls: Object.freeze({
    selectStation(index) {
      const idx = Number(index);
      if (!Number.isInteger(idx) || idx < 0 || idx >= STATION_CNT) return { ok: false, error: `Station index must be integer in [0, ${STATION_CNT - 1}]` };
      targetStationIdx = idx; commandMode = 'SCAN'; aiState.fill(1);
      triggerShockwave(0x38bdf8, Math.PI * 0.5, 1.7, 3.8);
      saveBinaryState();
      return { ok: true, station: STATIONS[idx].name, mode: commandMode };
    },
    route(srcStationIdx, dstStationIdx) {
      const s = Number(srcStationIdx), d = Number(dstStationIdx);
      if (!Number.isInteger(s) || s < 0 || s >= STATION_CNT || !Number.isInteger(d) || d < 0 || d >= STATION_CNT) {
        return { ok: false, error: `Station indices must be integers in [0, ${STATION_CNT - 1}]` };
      }
      if (s === d) return { ok: false, error: 'Source and destination stations must be distinct' };
      const res = computeDijkstraRoute(s, d, 0x34d399);
      saveBinaryState();
      return res;
    },
    runQKD(numQubits = 256, evePresent = false) {
      const q = Number(numQubits);
      if (!Number.isInteger(q) || q < 16 || q > 4096) return { ok: false, error: 'numQubits must be integer in [16, 4096]' };
      return { ok: true, ...runBB84QKD(q, Boolean(evePresent), 99) };
    },
    solveQUBO(lambdaFlow = 25.0) {
      const l = Number(lambdaFlow);
      if (!Number.isFinite(l) || l <= 0) return { ok: false, error: 'lambdaFlow must be positive finite number' };
      return solveMiniQUBO(l);
    },
    runSurfaceCode(distance = 3, pPhysical = 0.03, trials = 1000) {
      const p = Number(pPhysical), t = Number(trials);
      if (!Number.isFinite(p) || p < 0 || p > 0.5) return { ok: false, error: 'pPhysical must be in [0, 0.5]' };
      if (!Number.isInteger(t) || t < 1 || t > 10000) return { ok: false, error: 'trials must be integer in [1, 10000]' };
      return runSurfaceCodeTrials(Number(distance), p, t, 2026);
    },
    injectTraffic(burstCount = 16) {
      const count = Number(burstCount);
      if (!Number.isInteger(count) || count < 1 || count > MAX_PACKETS) return { ok: false, error: `Burst count must be integer in [1, ${MAX_PACKETS}]` };
      let spawned = 0;
      for (let k = 0; k < count; k++) {
        const src = Math.floor(Math.random() * AGENT_COUNT);
        const dst = (src + 1 + Math.floor(Math.random() * (AGENT_COUNT - 1))) % AGENT_COUNT;
        energy[src] = 1.0; cooldown[src] = 0.0;
        if (spawnPacket(src, dst, 6)) spawned++;
      }
      pendingSurge = true;
      triggerShockwave(0xfbbf24, Math.random() * Math.PI, 1.7, 4.6);
      return { ok: true, spawned, requested: count };
    },
    setFactionSpeed(factionIdx, speed) {
      const f = Number(factionIdx), spd = Number(speed);
      if (!Number.isInteger(f) || f < 0 || f >= FACTION_CNT) return { ok: false, error: `Faction index must be integer in [0, ${FACTION_CNT - 1}]` };
      if (!Number.isFinite(spd) || spd < 0.1 || spd > 8.0) return { ok: false, error: 'Speed must be finite number in [0.1, 8.0]' };
      FACTIONS[f].speed = spd; saveBinaryState();
      return { ok: true, faction: FACTIONS[f].name, speed: spd };
    },
    getStats() {
      let activePackets = 0;
      for (let p = 0; p < MAX_PACKETS; p++) activePackets += pktActive[p];
      let avgFps = 0, avgEdges = 0, avgUp = 0, avgPkt = 0;
      if (telemCount > 0) {
        for (let i = 0; i < telemCount; i++) { avgFps += telemFps[i]; avgEdges += telemEdges[i]; avgUp += telemUp[i]; avgPkt += telemPkt[i]; }
        const inv = 1.0 / telemCount;
        avgFps *= inv; avgEdges *= inv; avgUp *= inv; avgPkt *= inv;
      }
      return {
        version: '10.0', mode: commandMode, targetStation: STATIONS[targetStationIdx].name,
        arenaBytes: ARENA_OFFSETS.totalBytes, agents: AGENT_COUNT, tlePlanesLoaded: tleLoadedCount,
        activePackets, maxPackets: MAX_PACKETS, hopsDelivered: hopsDeliveredTotal, sessions: sessionsCount,
        wsTelemetry: hostTelem.online ? 'ONLINE' : 'OFFLINE',
        hostMetrics: { cpu: Number(hostTelem.cpu.toFixed(2)), ram: Number(hostTelem.ram.toFixed(2)), kvm: hostTelem.kvmActive },
        pqcLastRoute: lastRouteAttestation,
        activeRoute: routeLen > 0 ? { src: STATIONS[routeSrcStation]?.name, dst: STATIONS[routeDstStation]?.name, hops: routeLen } : null,
        selected: selectedType === 'NONE' ? null : { type: selectedType, index: selectedIndex, name: selectedType === 'STATION' ? STATIONS[selectedIndex].name : FACTIONS[faction[selectedIndex]].name },
        telemetryAvg120: { fps: Number(avgFps.toFixed(1)), edges: Math.round(avgEdges), uplinks: Math.round(avgUp), activePackets: Math.round(avgPkt) },
      };
    },
    command(rawCmd) {
      const cmd = String(rawCmd || '').trim().toLowerCase();
      if (cmd.includes('supernova') || cmd.includes('nova')) {
        commandMode = 'SUPERNOVA'; aiState.fill(3); pendingSurge = true;
        triggerShockwave(0xff3366, Math.PI * 0.5, 1.7, 5.8);
        triggerShockwave(0x38bdf8, 0.25, 1.7, 5.4);
      } else if (cmd.includes('defend')) { commandMode = 'DEFEND'; aiState.fill(2); }
      else if (cmd.includes('overdrive') || cmd.includes('boost')) { commandMode = 'OVERDRIVE'; aiState.fill(3); }
      else if (cmd.includes('scan')) { commandMode = 'SCAN'; aiState.fill(1); }
      else if (cmd.includes('reset')) {
        if (typeof localStorage !== 'undefined') { localStorage.removeItem(STORAGE_KEY_BIN); localStorage.removeItem(STORAGE_KEY_META); }
        commandMode = 'PATROL'; targetStationIdx = 0; routeLen = 0; routeSrcStation = -1; routeDstStation = -1;
        hopsDeliveredTotal = 0; pktActive.fill(0); waveActive.fill(0); initFreshAgents();
      } else { commandMode = 'PATROL'; aiState.fill(0); }
      saveBinaryState();
      return { ok: true, mode: commandMode };
    },
  }),
});

// -----------------------------------------------------------------------------
// 11. Auto-Discovering Chained-Command AI Copilot (Ollama + Offline Fallback)
// -----------------------------------------------------------------------------
(function mountSovereignAI() {
  if (typeof document === 'undefined') return;
  const existing = document.getElementById('sovereign-ai-bar');
  if (existing) existing.remove();

  let detectedModel = null;
  fetch(`${OLLAMA_BASE}/v1/models`)
    .then((r) => r.ok ? r.json() : null)
    .then((d) => { if (d && Array.isArray(d.data) && d.data[0]?.id) detectedModel = d.data[0].id; })
    .catch(() => { detectedModel = null; });

  const SYSTEM_PROMPT = `You control a 3D orbital satellite simulation via a JSON array of actions.
Respond ONLY with a valid JSON array of 1 or more objects from:
- {"action":"route","src":0,"dst":4}  (stations: 0=Port Moresby, 1=Tokyo, 2=Sydney, 3=Singapore, 4=London, 5=Frankfurt, 6=New York, 7=San Francisco, 8=Sao Paulo, 9=Nairobi, 10=Cape Town, 11=Reykjavik)
- {"action":"selectStation","idx":0}
- {"action":"injectTraffic","count":32}
- {"action":"setFactionSpeed","faction":0,"speed":2.4}
- {"action":"command","cmd":"supernova"|"defend"|"overdrive"|"scan"|"patrol"|"reset"}
- {"action":"runQKD","qubits":256,"eve":false}
- {"action":"solveQUBO","lambda":25}
- {"action":"runSurfaceCode","distance":3,"p":0.03,"trials":1000}
- {"action":"getStats"}`;

  function executeAction(obj) {
    const api = window.SOVEREIGN_SWARM && window.SOVEREIGN_SWARM.controls;
    if (!api) return { ok: false, error: 'SOVEREIGN_SWARM.controls not loaded' };
    switch (obj.action) {
      case 'route':           return api.route(obj.src, obj.dst);
      case 'selectStation':   return api.selectStation(obj.idx);
      case 'injectTraffic':   return api.injectTraffic(obj.count || 16);
      case 'setFactionSpeed': return api.setFactionSpeed(obj.faction, obj.speed);
      case 'command':         return api.command(obj.cmd);
      case 'runQKD':          return api.runQKD(obj.qubits || 256, Boolean(obj.eve));
      case 'solveQUBO':       return api.solveQUBO(obj.lambda || 25);
      case 'runSurfaceCode':  return api.runSurfaceCode(obj.distance || 3, obj.p || 0.03, obj.trials || 1000);
      case 'getStats':        return api.getStats();
      default:                return { ok: false, error: `Unknown action: ${obj.action}` };
    }
  }

  function offlineParseSingle(text) {
    const t = text.toLowerCase().trim();
    const names = STATIONS.map((s) => s.name.toLowerCase());
    const found = [];
    names.forEach((name, idx) => { if (t.includes(name)) found.push(idx); });
    if (t.includes('route') && found.length >= 2) return { action: 'route', src: found[0], dst: found[1] };
    if (t.includes('qkd')) return { action: 'runQKD', qubits: 256, eve: t.includes('eve') || t.includes('attack') };
    if (t.includes('qubo')) return { action: 'solveQUBO', lambda: 25 };
    if (t.includes('surface') || t.includes('qec')) return { action: 'runSurfaceCode', distance: t.includes('5') ? 5 : 3, p: 0.03, trials: 1000 };
    if (t.includes('traffic') || t.includes('burst') || t.includes('inject')) {
      const m = t.match(/\d+/);
      return { action: 'injectTraffic', count: m ? Math.min(MAX_PACKETS, parseInt(m[0], 10)) : 32 };
    }
    if (t.includes('stat')) return { action: 'getStats' };
    if (t.includes('supernova') || t.includes('nova')) return { action: 'command', cmd: 'supernova' };
    if (t.includes('defend')) return { action: 'command', cmd: 'defend' };
    if (t.includes('overdrive') || t.includes('boost')) return { action: 'command', cmd: 'overdrive' };
    if (t.includes('reset')) return { action: 'command', cmd: 'reset' };
    if (t.includes('patrol')) return { action: 'command', cmd: 'patrol' };
    if (found.length === 1) return { action: 'selectStation', idx: found[0] };
    return { action: 'command', cmd: text };
  }

  function offlineParseChain(text) {
    const parts = text.split(/,|;|\band\b/i).map((s) => s.trim()).filter(Boolean);
    return parts.length > 0 ? parts.map(offlineParseSingle) : [offlineParseSingle(text)];
  }

  async function askAI(prompt) {
    if (!detectedModel) return { source: 'LOCAL_PARSER', actions: offlineParseChain(prompt) };
    try {
      const res = await fetch(`${OLLAMA_BASE}/v1/chat/completions`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          model: detectedModel,
          messages: [{ role: 'system', content: SYSTEM_PROMPT }, { role: 'user', content: prompt }],
          stream: false, temperature: 0, max_tokens: 160,
        }),
      });
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      const data = await res.json();
      const raw = (data.choices?.[0]?.message?.content || '').trim();
      const match = raw.match(/\[[\s\S]*\]|\{[\s\S]*\}/);
      if (!match) throw new Error('No JSON in LLM output');
      const parsed = JSON.parse(match[0]);
      return { source: `OLLAMA:${detectedModel}`, actions: Array.isArray(parsed) ? parsed : [parsed] };
    } catch {
      return { source: 'LOCAL_PARSER', actions: offlineParseChain(prompt) };
    }
  }

  const bar = document.createElement('div');
  bar.id = 'sovereign-ai-bar';
  bar.style.cssText = `
    position: fixed; bottom: 16px; right: 16px; z-index: 9999;
    width: 372px; padding: 10px 12px; border-radius: 10px;
    background: rgba(8, 13, 28, 0.9); color: #e2e8f0;
    border: 1px solid rgba(52, 211, 153, 0.45);
    backdrop-filter: blur(12px);
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 11px;
  `;
  bar.innerHTML = `
    <div style="display:flex;justify-content:space-between;margin-bottom:4px;">
      <span style="color:#34d399;font-weight:700;">SOVEREIGN v10 · AI COPILOT</span>
      <span id="sai-src" style="color:#94a3b8;font-size:10px;">READY</span>
    </div>
    <div id="sai-strip" style="color:#64748b;font-size:9px;margin-bottom:6px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis;">ARENA ${ARENA_OFFSETS.totalBytes}B · PQC -- · FPS -- · WS OFFLINE</div>
    <div style="display:flex;gap:6px;">
      <input id="sai-in" type="text" placeholder="route port moresby to london, inject 32..." style="flex:1;padding:6px 8px;border-radius:6px;border:1px solid #334155;background:#020617;color:#f8fafc;font-size:11px;outline:none;" />
      <button id="sai-go" style="padding:0 10px;border-radius:6px;border:1px solid #34d399;background:rgba(52,211,153,0.16);color:#34d399;cursor:pointer;font-weight:700;">RUN</button>
    </div>
    <pre id="sai-out" style="margin:6px 0 0;color:#cbd5e1;font-size:10px;max-height:110px;overflow:auto;white-space:pre-wrap;">Waiting for order...</pre>
  `;
  document.body.appendChild(bar);

  const input = bar.querySelector('#sai-in');
  const out   = bar.querySelector('#sai-out');
  const srcEl = bar.querySelector('#sai-src');
  const strip = bar.querySelector('#sai-strip');

  setInterval(() => {
    const fps = telemCount > 0 ? Math.round(telemFps[(telemCursor + TELEM_LEN - 1) % TELEM_LEN]) : 0;
    const pqc = lastRouteAttestation ? (lastRouteAttestation.pqcValid ? 'VALID' : 'INVALID') : '--';
    strip.textContent = `ARENA ${ARENA_OFFSETS.totalBytes}B · PQC ${pqc} · FPS ${fps} · WS ${hostTelem.online ? 'ONLINE' : 'OFFLINE'}`;
  }, 500);

  async function submit() {
    const q = input.value.trim();
    if (!q) return;
    srcEl.textContent = 'THINKING...';
    const { source, actions } = await askAI(q);
    srcEl.textContent = source;
    const receipts = actions.map((act) => ({ action: act.action, result: executeAction(act) }));
    out.textContent = JSON.stringify(receipts.length === 1 ? receipts[0].result : receipts, null, 2);
    input.value = '';
  }

  bar.querySelector('#sai-go').addEventListener('click', submit);
  input.addEventListener('keydown', (e) => { if (e.key === 'Enter') submit(); });
})();

// -----------------------------------------------------------------------------
// 12. Constant-Velocity Frame Kernel (Zero Heap Allocations)
// -----------------------------------------------------------------------------
const tmpVec = new THREE.Vector3();

return (t) => {
  const dt = Math.min(0.035, Math.max(0.001, t - lastT));
  lastT = t;
  currentSimTime += dt;
  pulseTimer += dt;
  saveTimer += dt;
  rerouteTimer += dt;

  earthMesh.rotation.y = currentSimTime * 0.065;
  cloudMesh.rotation.y = currentSimTime * 0.095;
  sunDir.set(Math.cos(currentSimTime * 0.09), 0.28, Math.sin(currentSimTime * 0.09)).normalize();
  sunOrb.position.copy(sunDir).multiplyScalar(14);
  earthMesh.material.uniforms.uSunDir.value.copy(sunDir);
  earthMesh.material.uniforms.uTime.value = currentSimTime;
  earthMesh.material.uniforms.uRam.value = hostTelem.ram;
  stationMat.color.setHex(hostTelem.kvmActive ? 0x34d399 : 0xffd166);
  earthMesh.updateMatrixWorld();

  for (let s = 0; s < STATION_CNT; s++) {
    tmpVec.copy(stationLocal[s]).applyMatrix4(earthMesh.matrixWorld);
    const si = s * 3;
    stWorld[si] = tmpVec.x; stWorld[si + 1] = tmpVec.y; stWorld[si + 2] = tmpVec.z;
  }

  // Dynamic LOS Auto-Reroute Watch (every 0.5s)
  if (rerouteTimer >= 0.5 && routeLen > 1 && routeSrcStation >= 0 && routeDstStation >= 0) {
    rerouteTimer = 0.0;
    let broken = false;
    for (let k = 0; k + 1 < routeLen; k++) {
      const a = routeNodes[k], b = routeNodes[k + 1];
      if (!hasLineOfSight(px[a], py[a], pz[a], px[b], py[b], pz[b], LOS_MIN_R_SQ)) { broken = true; break; }
    }
    if (broken) computeDijkstraRoute(routeSrcStation, routeDstStation, 0x38bdf8);
  }

  for (let w = 0; w < MAX_WAVES; w++) {
    if (waveActive[w] === 0) continue;
    waveAge[w] += dt;
    const p = waveAge[w] * 0.625;
    if (p >= 1.0) { waveActive[w] = 0; waveMeshes[w].visible = false; continue; }
    const e = 1.0 - (1.0 - p) * (1.0 - p) * (1.0 - p);
    waveMeshes[w].scale.setScalar(waveStart[w] + (waveEnd[w] - waveStart[w]) * e);
    waveMeshes[w].material.opacity = (1.0 - p) * 0.85;
  }

  gridHead.fill(-1);
  for (let i = 0; i < AGENT_COUNT; i++) {
    const h = getCellIndex(px[i], py[i], pz[i]);
    gridNext[i] = gridHead[h];
    gridHead[h] = i;
  }

  let uplinkCount = 0;
  const shouldPulse = pendingSurge || pulseTimer >= 1.6;
  if (pulseTimer >= 1.6) pulseTimer = 0.0;

  for (let s = 0; s < STATION_CNT; s++) {
    const si = s * 3;
    const sx = stWorld[si], sy = stWorld[si + 1], sz = stWorld[si + 2];
    const invLen = 1.0 / (Math.hypot(sx, sy, sz) || 1.0);
    const snx = sx * invLen, sny = sy * invLen, snz = sz * invLen;
    let bestIdx = -1, bestDistSq = 2.7225;
    for (let i = 0; i < AGENT_COUNT; i++) {
      const dx = px[i] - sx, dy = py[i] - sy, dz = pz[i] - sz;
      const dSq = dx * dx + dy * dy + dz * dz;
      const dotN = dx * snx + dy * sny + dz * snz;
      if (dSq < bestDistSq && dotN > 0.0 && (dotN * dotN) > 0.01 * dSq) { bestDistSq = dSq; bestIdx = i; }
    }
    if (bestIdx >= 0 && uplinkCount < MAX_UPLINKS) {
      const ui = uplinkCount * 6;
      uplinkPos[ui] = sx; uplinkPos[ui + 1] = sy; uplinkPos[ui + 2] = sz;
      uplinkPos[ui + 3] = px[bestIdx]; uplinkPos[ui + 4] = py[bestIdx]; uplinkPos[ui + 5] = pz[bestIdx];
      const isTarget = s === targetStationIdx && commandMode === 'SCAN';
      uplinkCol[ui] = isTarget ? 0.22 : 1.0; uplinkCol[ui + 1] = isTarget ? 0.95 : 0.82; uplinkCol[ui + 2] = isTarget ? 1.0 : 0.35;
      uplinkCol[ui + 3] = 0.25; uplinkCol[ui + 4] = 0.92; uplinkCol[ui + 5] = 1.0;
      uplinkCount++;
      if (shouldPulse && (pendingSurge || (s & 1) === 0)) { energy[bestIdx] = 1.0; cooldown[bestIdx] = 0.0; }
    }
  }
  pendingSurge = false;

  const isNova = commandMode === 'SUPERNOVA';
  const radiusScale = isNova ? (0.95 + 0.28 * Math.sin(currentSimTime * 5.0)) : (commandMode === 'DEFEND' ? 0.88 : 1.0);
  const speedScale  = isNova ? 2.15 : (commandMode === 'OVERDRIVE' ? 1.65 : (commandMode === 'DEFEND' ? 1.2 : 1.0));
  const tsi = targetStationIdx * 3;
  const tx = stWorld[tsi] * 1.32, ty = stWorld[tsi + 1] * 1.32, tz = stWorld[tsi + 2] * 1.32;

  let edgeCount = 0;
  let coneCount = 0;
  for (let i = 0; i < AGENT_COUNT; i++) {
    const fi = faction[i], spec = FACTIONS[fi];
    const ix = px[i], iy = py[i], iz = pz[i];
    const cx = Math.max(0, Math.min(GRID_DIM - 1, Math.floor(ix * INV_CELL) + GRID_OFFSET));
    const cy = Math.max(0, Math.min(GRID_DIM - 1, Math.floor(iy * INV_CELL) + GRID_OFFSET));
    const cz = Math.max(0, Math.min(GRID_DIM - 1, Math.floor(iz * INV_CELL) + GRID_OFFSET));

    let sepX = 0, sepY = 0, sepZ = 0;
    for (let ox = -1; ox <= 1; ox++) {
      const nx = cx + ox; if (nx < 0 || nx >= GRID_DIM) continue;
      for (let oy = -1; oy <= 1; oy++) {
        const ny = cy + oy; if (ny < 0 || ny >= GRID_DIM) continue;
        for (let oz = -1; oz <= 1; oz++) {
          const nz = cz + oz; if (nz < 0 || nz >= GRID_DIM) continue;
          let j = gridHead[nx + ny * GRID_DIM + nz * (GRID_DIM * GRID_DIM)];
          while (j !== -1) {
            if (j !== i) {
              const dx = px[j] - ix, dy = py[j] - iy, dz = pz[j] - iz;
              const dSq = dx * dx + dy * dy + dz * dz;
              if (dSq < NEIGHBOR_SQ) {
                if (j > i && edgeCount < MAX_EDGES && hasLineOfSight(ix, iy, iz, px[j], py[j], pz[j], LOS_MIN_R_SQ)) {
                  const fade = 1.0 - Math.sqrt(dSq) * INV_CELL;
                  const boost = Math.max(energy[i], energy[j]) * (isNova ? 1.4 : 0.95);
                  const li = edgeCount * 6;
                  linePos[li] = ix; linePos[li + 1] = iy; linePos[li + 2] = iz;
                  linePos[li + 3] = px[j]; linePos[li + 4] = py[j]; linePos[li + 5] = pz[j];
                  if (fi === faction[j]) {
                    lineCol[li] = Math.min(1, spec.color.r * fade + boost);
                    lineCol[li + 1] = Math.min(1, spec.color.g * fade + boost);
                    lineCol[li + 2] = Math.min(1, spec.color.b * fade + boost);
                  } else {
                    const c = 0.42 * fade + boost * 0.68;
                    lineCol[li] = c; lineCol[li + 1] = c * 1.1; lineCol[li + 2] = c * 1.32;
                  }
                  lineCol[li + 3] = lineCol[li]; lineCol[li + 4] = lineCol[li + 1]; lineCol[li + 5] = lineCol[li + 2];
                  edgeCount++;
                }
                if (dSq < SEP_DIST_SQ && dSq > 1e-4) { const inv = 1.0 / dSq; sepX -= dx * inv; sepY -= dy * inv; sepZ -= dz * inv; }
              }
            }
            j = gridNext[j];
          }
        }
      }
    }

    const dist = Math.hypot(ix, iy, iz) || 0.001, invD = 1.0 / dist;
    const err = spec.targetRadius * radiusScale - dist;
    const nX = nxArr[i], nY = nyArr[i], nZ = nzArr[i];
    const pnx = ix * invD, pny = iy * invD, pnz = iz * invD;
    const tangX = nY * pnz - nZ * pny, tangY = nZ * pnx - nX * pnz, tangZ = nX * pny - nY * pnx;
    const tangGain = isNova ? 2.4 : 1.35;

    let ax = pnx * err * 2.5 + tangX * tangGain + sepX * 1.5;
    let ay = pny * err * 2.5 + tangY * tangGain + sepY * 1.5;
    let az = pnz * err * 2.5 + tangZ * tangGain + sepZ * 1.5;

    if (commandMode === 'SCAN' && (fi === 0 || fi === 1)) {
      ax += (tx - ix) * 1.15; ay += (ty - iy) * 1.15; az += (tz - iz) * 1.15;
      if (fi === 0 && coneCount < MAX_CONES) {
        const ci = coneCount * 6;
        conePos[ci] = ix; conePos[ci + 1] = iy; conePos[ci + 2] = iz;
        conePos[ci + 3] = pnx * EARTH_RADIUS; conePos[ci + 4] = pny * EARTH_RADIUS; conePos[ci + 5] = pnz * EARTH_RADIUS;
        coneCount++;
      }
    }

    vx[i] += ax * dt; vy[i] += ay * dt; vz[i] += az * dt;
    const spdSq = vx[i] * vx[i] + vy[i] * vy[i] + vz[i] * vz[i];
    const maxSpd = spec.speed * speedScale * (1.0 + energy[i] * 0.4);
    if (spdSq > maxSpd * maxSpd) { const k = maxSpd / Math.sqrt(spdSq); vx[i] *= k; vy[i] *= k; vz[i] *= k; }
    px[i] += vx[i] * dt; py[i] += vy[i] * dt; pz[i] += vz[i] * dt;
    const ndSq = px[i] * px[i] + py[i] * py[i] + pz[i] * pz[i];
    if (ndSq < MIN_ALT * MIN_ALT) { const s = MIN_ALT / Math.sqrt(ndSq || 1e-6); px[i] *= s; py[i] *= s; pz[i] *= s; }

    energy[i] = Math.max(isNova ? 0.35 : 0.0, energy[i] - dt * 0.82);
    cooldown[i] = Math.max(0.0, cooldown[i] - dt);

    const e = energy[i], pi = i * 3, ti = i * 6;
    pointPos[pi] = px[i]; pointPos[pi + 1] = py[i]; pointPos[pi + 2] = pz[i];
    pointCol[pi] = Math.min(1, spec.color.r + e * (isNova ? 1.2 : 0.9));
    pointCol[pi + 1] = Math.min(1, spec.color.g + e * 0.9);
    pointCol[pi + 2] = Math.min(1, spec.color.b + e * 0.9);
    const tailLen = (0.2 + e * 0.18) * (isNova ? 2.1 : 1.0);
    trailPos[ti] = px[i]; trailPos[ti + 1] = py[i]; trailPos[ti + 2] = pz[i];
    trailPos[ti + 3] = px[i] - vx[i] * tailLen; trailPos[ti + 4] = py[i] - vy[i] * tailLen; trailPos[ti + 5] = pz[i] - vz[i] * tailLen;
    trailCol[ti] = pointCol[pi]; trailCol[ti + 1] = pointCol[pi + 1]; trailCol[ti + 2] = pointCol[pi + 2];
    trailCol[ti + 3] = 0; trailCol[ti + 4] = 0; trailCol[ti + 5] = 0;
  }

  let routeSegs = 0;
  if (routeLen > 0 && routeSrcStation >= 0 && routeDstStation >= 0) {
    const ssi = routeSrcStation * 3, dsi = routeDstStation * 3;
    const first = routeNodes[0];
    let ri = routeSegs * 6;
    routePos[ri] = stWorld[ssi]; routePos[ri + 1] = stWorld[ssi + 1]; routePos[ri + 2] = stWorld[ssi + 2];
    routePos[ri + 3] = px[first]; routePos[ri + 4] = py[first]; routePos[ri + 5] = pz[first];
    routeSegs++;
    for (let k = 0; k + 1 < routeLen; k++) {
      const a = routeNodes[k], b = routeNodes[k + 1];
      ri = routeSegs * 6;
      routePos[ri] = px[a]; routePos[ri + 1] = py[a]; routePos[ri + 2] = pz[a];
      routePos[ri + 3] = px[b]; routePos[ri + 4] = py[b]; routePos[ri + 5] = pz[b];
      routeSegs++;
    }
    const last = routeNodes[routeLen - 1];
    ri = routeSegs * 6;
    routePos[ri] = px[last]; routePos[ri + 1] = py[last]; routePos[ri + 2] = pz[last];
    routePos[ri + 3] = stWorld[dsi]; routePos[ri + 4] = stWorld[dsi + 1]; routePos[ri + 5] = stWorld[dsi + 2];
    routeSegs++;
  }

  let activePkts = 0;
  const pktSpeed = (isNova ? 5.8 : (commandMode === 'OVERDRIVE' ? 4.8 : 3.2)) * (0.85 + hostTelem.cpu * 0.7);
  for (let p = 0; p < MAX_PACKETS; p++) {
    if (pktActive[p] === 0) continue;
    pktT[p] += dt * pktSpeed;
    if (pktT[p] >= 1.0) { pktActive[p] = 0; energy[pktTo[p]] = 1.0; hopsDeliveredTotal++; continue; }
    const u = pktT[p], src = pktFrom[p], dst = pktTo[p];
    const mx = px[src] + (px[dst] - px[src]) * u, my = py[src] + (py[dst] - py[src]) * u, mz = pz[src] + (pz[dst] - pz[src]) * u;
    const oi = activePkts * 3, ai = activePkts * 6;
    pktPos[oi] = mx; pktPos[oi + 1] = my; pktPos[oi + 2] = mz;
    pktArcPos[ai] = px[src]; pktArcPos[ai + 1] = py[src]; pktArcPos[ai + 2] = pz[src];
    pktArcPos[ai + 3] = mx; pktArcPos[ai + 4] = my; pktArcPos[ai + 5] = mz;
    activePkts++;
  }

  telemFps[telemCursor]   = 1.0 / dt;
  telemEdges[telemCursor] = edgeCount;
  telemUp[telemCursor]    = uplinkCount;
  telemPkt[telemCursor]   = activePkts;
  telemCursor = (telemCursor + 1) % TELEM_LEN;
  if (telemCount < TELEM_LEN) telemCount++;

  if (saveTimer >= 3.0) { saveBinaryState(); saveTimer = 0.0; }

  uplinkGeo.attributes.position.needsUpdate = true; uplinkGeo.attributes.color.needsUpdate = true; uplinkGeo.setDrawRange(0, uplinkCount * 2);
  agentGeo.attributes.position.needsUpdate = true;  agentGeo.attributes.color.needsUpdate = true;
  trailGeo.attributes.position.needsUpdate = true;  trailGeo.attributes.color.needsUpdate = true;
  lineGeo.attributes.position.needsUpdate = true;   lineGeo.attributes.color.needsUpdate = true;   lineGeo.setDrawRange(0, edgeCount * 2);
  pktGeo.attributes.position.needsUpdate = true;    pktGeo.setDrawRange(0, activePkts);
  pktArcGeo.attributes.position.needsUpdate = true; pktArcGeo.setDrawRange(0, activePkts * 2);
  routeGeo.attributes.position.needsUpdate = true;  routeGeo.setDrawRange(0, routeSegs * 2);
  coneGeo.attributes.position.needsUpdate = true;   coneGeo.setDrawRange(0, coneCount * 2);
};
