#!/usr/bin/env python3
import os

def read_mem():
    values = {}
    with open("/proc/meminfo") as f:
        for line in f:
            key, value = line.split(":", 1)
            fields = value.split()
            values[key] = int(fields[0]) * 1024
    return values

def read_psi():
    result = {}
    try:
        with open("/proc/pressure/memory") as f:
            for line in f:
                fields = dict(x.split("=") for x in line.split()[1:])
                result[line.split()[0]] = fields
    except OSError:
        pass
    return result

m = read_mem()
total = m["MemTotal"]
available = m["MemAvailable"]
used = total - available
pct = used * 100 / total

print("SUPERPC / MEMORY")
print(f"total       {total / 2**30:9.2f} GiB")
print(f"used        {used / 2**30:9.2f} GiB")
print(f"available   {available / 2**30:9.2f} GiB")
print(f"utilization {pct:9.2f} %")
print(f"swap total  {m.get('SwapTotal', 0) / 2**30:9.2f} GiB")
print(f"swap free   {m.get('SwapFree', 0) / 2**30:9.2f} GiB")

for kind, fields in read_psi().items():
    print(f"PSI {kind:7s} avg10={fields.get('avg10', '?')} "
          f"avg60={fields.get('avg60', '?')} "
          f"total={fields.get('total', '?')}")

if pct >= 95:
    print("STATE       CRITICAL")
elif pct >= 85:
    print("STATE       PRESSURE")
else:
    print("STATE       NORMAL")
