# Graveyard of Dead Features

Everything deliberately killed because it served ego, not truth:

1. **Dynamic Service Registry / Discovery Mesh**
   Addresses and ring paths on Dellamarie are known at boot. A registry is bureaucracy.
2. **JSON Telemetry Over Local Sockets**
   Serializing strings between C processes on the same die is pure waste. Use fixed binary structs.
3. **Verbose INFO Logging Pipeline**
   Healthy machines are silent. Emit output only on boundary or invariant violations.
4. **Cloud-Tethered Review Daemons in the Substrate Path**
   Verify locally with compiler warnings-as-errors, bare-metal probes, and human reading.
5. **Multi-Layer Wrapper Frameworks**
   Failed the 5 Lines vs. 1 Line test. Honest pointer arithmetic outlives clever abstractions.
