#!/usr/bin/env python3
"""Compare the computation unit of the ADCC (ADC with computation) in MDB and in basil-sim.

One C program per part runs a table of configurations (mode, shift, repeat count, error calculation, threshold test,
double sampling; directed ones, then random ones) with a few conversions each, and keeps the computation registers after
every conversion. The analog inputs are pin voltages in MDB; the codes MDB makes of them are basil-sim's [[adc]] stimulus.

MDB departs from the data sheets in many places, which `compared` lists (docs/FACTS-SIM.md D-SIM-20). By default only the
registers it models as they say are compared; --all compares everything, to look at the departures.

Usage: adc_diff.py [--device 18F27Q10 ...] [--tests N] [--seed N] [--show N] [--all]     (needs XC8 and MDB)
"""
import argparse
import glob
import hashlib
import os
import random
import re
import shutil
import subprocess
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor

ROOT = os.path.abspath(os.path.dirname(os.path.abspath(__file__)) + "/..")
XC8 = "/opt/microchip/xc8/v4.00/bin/xc8-cc"
MDB = "/opt/microchip/mplabx/v6.35/mplab_platform/bin/mdb.sh"
CACHE = ROOT + "/target/adc_diff"
PACKS = os.path.expanduser("~/.mchp_packs/Microchip")
VOLTS = ["1.0V", "1.2V", "0.3V"]  # RA0, RA1, RA2: MDB makes 12-bit codes of them (VDD 5 V) on a 10-bit part too, so keep them under 1024
CONV = 6  # conversions of a configuration
REGS = ["ADRESL", "ADRESH", "ADPREVL", "ADPREVH", "ADCNT", "ADSTAT", "ADACCL", "ADACCH", "ADFLTRL", "ADFLTRH", "ADERRL", "ADERRH", "ADCON0", "ADCON2", "FLAGS", "ADACCU"]
WORDS = [("ADRES", 0), ("ADPREV", 2), ("ADFLTR", 8), ("ADERR", 10)]

SOURCE = """
#include <xc.h>
#pragma config WDTE = OFF
typedef struct { unsigned char con0, con1, con2, con3, rpt; unsigned int stpt, lth, uth; } cfg_t;
const cfg_t cfg[%(n)d] = { %(table)s };
volatile unsigned char snap[%(size)d];
void done(void) { while (1) { NOP(); } }
void main(void) {
    unsigned int p = 0;
    unsigned char i, k, n;
    for (i = 0; i < %(n)d; i++) {
        ADCON0 = 0; ADCLK = 0;
        ADRESH = 0; ADRESL = 0; ADPREVH = 0; ADPREVL = 0;
        ADCON1 = cfg[i].con1; ADCON3 = cfg[i].con3; ADRPT = cfg[i].rpt;
        ADSTPTH = (unsigned char)(cfg[i].stpt >> 8); ADSTPTL = (unsigned char)cfg[i].stpt;
        ADLTHH = (unsigned char)(cfg[i].lth >> 8); ADLTHL = (unsigned char)cfg[i].lth;
        ADUTHH = (unsigned char)(cfg[i].uth >> 8); ADUTHL = (unsigned char)cfg[i].uth;
        ADCON0 = cfg[i].con0;
        ADCON2 = cfg[i].con2 | 8;                       /* clear the accumulator, as the program must */
        for (n = 0; n < 50 && (ADCON2 & 8); n++) { }
        ADFLTRH = 0; ADFLTRL = 0;
        ADIF = 0; ADTIF = 0;
        for (k = 0; k < %(conv)d; k++) {
            ADPCH = k %% 3;
            ADCON0 |= 1;
            %(wait)s
            snap[p++] = ADRESL; snap[p++] = ADRESH; snap[p++] = ADPREVL; snap[p++] = ADPREVH;
            snap[p++] = ADCNT; snap[p++] = ADSTAT; snap[p++] = ADACCL; snap[p++] = ADACCH;
            snap[p++] = ADFLTRL; snap[p++] = ADFLTRH; snap[p++] = ADERRL; snap[p++] = ADERRH;
            snap[p++] = ADCON0; snap[p++] = ADCON2;
            n = 0; if (ADIF) n |= 1; if (ADTIF) n |= 2;
            snap[p++] = n;
            snap[p++] = %(accu)s;
            ADIF = 0; ADTIF = 0;
        }
    }
    done();
}
"""


def table(count, seed):
    """(description, con0, con1, con2, con3, rpt, stpt, lth, uth); ADCON0 = ON, right justified."""
    t = []
    for md in range(5):  # each mode with each error calculation, always interrupting
        for calc in (0, 1, 2, 4, 5, 6, 7):
            t.append((0x84, 0, (1 if md else 0) << 4 | md, calc << 4 | 7, 2, 100, 0, 300))
    for md in (0, 1, 3, 4):  # double sampling
        for calc in (0, 1, 2):
            t.append((0x84, 1, 0x20 | md, calc << 4 | 7, 2, 50, 0, 300))
    for tmd in range(8):  # each threshold test, single conversions
        t.append((0x84, 0, 0, 0x60 | tmd, 0, 0, 300, 500))
    t.append((0x84, 0, 0x90, 0x47, 3, 0, 0, 0))  # PSIS = 1
    t.append((0x80, 0, 0x11, 0x57, 3, 0, 0, 0))  # left justified
    r = random.Random(seed)
    for _ in range(count):
        t.append((r.choice((0x84, 0x84, 0x80)), r.choice((0, 0, 1)), r.choice((0, 0, 0x80)) | r.randint(1, 6) << 4 | r.randint(0, 4),
                  r.choice((0, 1, 2, 4, 5, 6, 7)) << 4 | r.randint(0, 7), r.randint(0, 5), r.randint(0, 1023), r.randint(-600, 600) & 0xFFFF, r.randint(-600, 900) & 0xFFFF))
    return t


# Equal thresholds, and sums that need all the bits of the accumulator (bursts of 255 samples: these wait for GO without a limit).
EXTRA = [(0x84, 0, 0, 0x10 | tmd, 0, 0, lo, hi) for lo, hi in ((819, 900), (700, 819)) for tmd in range(1, 7)] + [
    (0x84, 0, 0x13, 0x57, 255, 0, 0, 300), (0x84, 0, 0x63, 0x57, 255, 0, 0, 300), (0x84, 0, 0x61, 0x57, 2, 0, 0, 300)]
WAIT = "for (n = 0; n < 250 && (ADCON0 & 1); n++) { }"


def dfp(part):
    fam = "PIC18F-Q_DFP" if "Q" in part else "PIC16F1xxxx_DFP" if part.startswith("16F1") else "PIC18F-K_DFP"
    d = sorted(glob.glob(f"{PACKS}/{fam}/*/xc8"), key=lambda p: [int(x) for x in p.split("/")[-2].split(".")])
    return d[-1]


PER = CONV * len(REGS)


def chunks(part, cfgs):
    n = (700 if part.startswith("16F13") else 1200 if part.startswith("16") else 2600) // PER  # what fits the RAM
    return [c[i:i + n] for c in (cfgs, EXTRA) for i in range(0, len(c), n)]


def run_mdb(part, part_cfg, d):
    """Build the program of these configurations in folder `d` and return what MDB leaves in `snap`."""
    os.mkdir(d)
    size = PER * len(part_cfg)
    rows = ", ".join("{" + ", ".join(map(str, x)) + "}" for x in part_cfg)
    accu = "0" if part.endswith("Q10") else "ADACCU"
    source = SOURCE % dict(n=len(part_cfg), table=rows, size=size, conv=CONV, accu=accu, wait="while (ADCON0 & 1) { }" if part_cfg[0] in EXTRA else WAIT)
    # MDB's answer to one program is always the same, and it takes most of the time: keep it under target/.
    key = hashlib.sha256(repr((part, source, VOLTS, MDB, XC8, dfp(part))).encode()).hexdigest()[:24]
    kept = f"{CACHE}/{key}"
    open(d + "/p.c", "w").write(source)
    r = subprocess.run([XC8, f"-mcpu={part}", f"-mdfp={dfp(part)}", "-O1", "-g", "-gdwarf-3", "-o", d + "/p.elf", d + "/p.c"], capture_output=True, text=True, cwd=d)
    if r.returncode:
        raise SystemExit(f"{part}: XC8 failed\n{r.stdout}{r.stderr}")
    if os.path.exists(kept + ".bin"):
        return open(kept + ".bin", "rb").read()
    sym = {m.group(1): int(m.group(2), 16) for m in re.finditer(r"^(_\w+) ([0-9A-F]+) ", open(d + "/p.sym").read(), re.M)}
    pins = "".join(f"write pin RA{i} {v}\n" for i, v in enumerate(VOLTS))
    open(d + "/p.mdb", "w").write(f"device PIC{part}\nhwtool sim\nprogram {d}/p.elf\n{pins}break done\nrun\nwait 60000\nx /{size}xb 0x{sym['_snap']:X}\nquit\n")
    mo = subprocess.run([MDB, d + "/p.mdb"], capture_output=True, text=True, stdin=subprocess.DEVNULL, timeout=300).stdout
    open(d + "/mdb.log", "w").write(mo)
    m = re.search(r"x /\d+xb 0x[0-9A-Fa-f]+\n((?:[0-9a-f]{2}\s+)+)", mo)
    if not m:
        raise SystemExit(f"{part}: no dump from MDB\n{mo[-1500:]}")
    snap = bytes(int(x, 16) for x in m.group(1).split())[:size]
    os.makedirs(CACHE, exist_ok=True)
    open(kept + ".bin", "wb").write(snap)
    return snap


def run_sim(part, size, codes, d):
    open(d + "/s.toml", "w").write("".join(f"[[adc]]\nchannel = {i}\nvalue = {v}\n" for i, v in enumerate(codes)))
    so = subprocess.run([ROOT + "/target/release/basil-sim", d + "/p.elf", "--device", part, "--stim", d + "/s.toml", "--until", "done", "--dump", f"snap:{size}"], capture_output=True, text=True, timeout=300)
    m = re.search(r"^snap = .*\(([0-9A-Fa-f ]+)\)", so.stdout, re.M)
    if not m:
        raise SystemExit(f"{part}: no dump from basil-sim\n{so.stdout[-800:]}{so.stderr[-800:]}")
    return bytes(int(x, 16) for x in m.group(1).split())


def compared(part, cfg, k, t):
    """The bits of each byte of snapshot `k` that are compared; `t` is MDB's snapshot.

    Left out, because MDB differs from the data sheet: ADFLTR (shifted left instead of right) and what uses it (CALC 2, 4, 5,
    7, PSIS = 1 outside basic mode); the Q10's CALC 6; ADCNT in basic mode (counts); average and burst average after the
    first ADRPT samples (never cleared); double sampling (every sample is a computation, ADPREV = ADRES); left justified results (summed as
    they are shown, and 12 bits on the Q10); AOV (set by nothing seen here); a signed threshold test (it compares without a sign)."""
    c0, c1, c2, c3, rpt, st, lo, hi = cfg
    md, calc, psis, m = c2 & 7, c3 >> 4, c2 >> 7, [0] * len(REGS)
    m[REGS.index("ADCON0")] = m[REGS.index("ADCON2")] = 0xFF
    m[REGS.index("FLAGS")] = 1  # ADIF
    word = lambda n: (REGS.index(n + "L"), REGS.index(n + "H"))
    left = not c0 & 4
    if not (left and part.endswith("Q10")):
        for i in word("ADRES") + (word("ADPREV") if not psis and md != 3 and not c1 & 1 else ()):
            m[i] = 0xFF
    if left or c1 & 1:
        return m
    if md in (1, 4) or md == 2 and k < rpt or md == 3 and k == 0:
        for i in word("ADACC") + (REGS.index("ADACCU"), REGS.index("ADCNT")):
            m[i] = 0xFF
    if calc in (0, 1) and not (calc == 0 and (psis or md == 3)):
        a, b = word("ADERR")
        m[a] = m[b] = 0xFF
        if md < 2 or md == 4 or md == 2 and k < rpt:
            tested = md < 2 or k + 1 >= rpt  # until then UTHR and LTHR hold what the configuration before left
            if not tested:
                m[REGS.index("FLAGS")] = 3
            elif not (t[b] | lo >> 8 | hi >> 8) & 0x80:
                m[REGS.index("ADSTAT")] = 0x70  # UTHR, LTHR, MATH
                m[REGS.index("FLAGS")] = 3
    return m


def first_adres(part, i, k):
    """Bytes of ADRES that count: none after the first conversion of a program on a 16F180x6, where MDB shows 0 though its ADERR, ADACC and
    the next ADPREV have the code."""
    return 0 if part.startswith("16F180") and i == k == 0 else 0xFF


def show(b):
    w = " ".join(f"{n}={b[i] | b[i + 1] << 8:04X}" for n, i in WORDS)
    return f"{w} ACC={b[6] | b[7] << 8 | b[15] << 16:05X} CNT={b[4]} STAT={b[5]:02X} CON0={b[12]:02X} CON2={b[13]:02X} IF={b[14]}"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--device", action="append")
    ap.add_argument("--tests", type=int, default=20, help="random configurations")
    ap.add_argument("--limit", type=int, help="only the first configurations of the table")
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--show", type=int, default=12, help="differing configurations to print per part")
    ap.add_argument("--all", action="store_true", help="compare the registers MDB is known to model differently too")
    ap.add_argument("--jobs", type=int, default=3, help="MDB instances at a time")
    ap.add_argument("--keep", help="keep the work files in this folder")
    a = ap.parse_args()
    parts = a.device or ["18F27Q10", "18F16Q41", "16F13145", "16F18056"]  # MDB never ends a conversion of the PIC16F171xx
    cfgs = table(a.tests, a.seed)[:a.limit]
    tmp = a.keep or tempfile.mkdtemp(prefix="adcdiff-")
    os.makedirs(tmp, exist_ok=True)
    bad = 0
    try:
        jobs = [(part, c, f"{tmp}/{part}_{i}") for part in parts for i, c in enumerate(chunks(part, cfgs))]
        with ThreadPoolExecutor(a.jobs) as pool:  # every job is an MDB (a Java program) of its own
            theirs = list(pool.map(lambda j: run_mdb(*j), jobs))
            for part in parts:
                mine = [(j, t) for j, t in zip(jobs, theirs) if j[0] == part]
                first = mine[0][1]  # the codes of the three pins, from the first configuration (right justified); its second round: see `first_adres`
                codes = [first[k * len(REGS)] | first[k * len(REGS) + 1] << 8 for k in range(3, 6)]
                res = []
                for (_, c, d), t in mine:
                    o = run_sim(part, len(t), codes, d)
                    res += [(cfg, t[i * PER:(i + 1) * PER], o[i * PER:(i + 1) * PER], i) for i, cfg in enumerate(c)]
                same, bits = [], 0
                for cfg, t, o, i in res:
                    masks = [b"\xff" * len(REGS) if a.all else compared(part, cfg, k, t[k * len(REGS):]) for k in range(CONV)]
                    masks = b"".join(bytes(x & first_adres(part, i, k) if r in (0, 1) else x for r, x in enumerate(m)) for k, m in enumerate(masks))
                    bits += sum(x.bit_count() for x in masks)
                    same.append(all((x ^ y) & z == 0 for x, y, z in zip(t, o, masks)))
                diff = [r for r, ok in zip(res, same) if not ok]
                bad += len(diff)
                print(f"{part}: codes {codes}, {len(res)} configurations, {100 * bits // (8 * PER * len(res))}% of the register bits compared, {len(diff)} differ")
                for cfg, t, o, _ in diff[:a.show]:
                    c0, c1, c2, c3, rpt, st, lo, hi = cfg
                    print(f" MD={c2 & 7} CRS={c2 >> 4 & 7} PSIS={c2 >> 7} DSEN={c1 & 1} CALC={c3 >> 4} TMD={c3 & 7} RPT={rpt} STPT={st:04X} LTH={lo:04X} UTH={hi:04X} FM={c0 >> 2 & 3}")
                    for k in range(CONV):
                        x, y = t[k * len(REGS):(k + 1) * len(REGS)], o[k * len(REGS):(k + 1) * len(REGS)]
                        print(f"  {k} mdb {show(x)}" + ("" if x == y else f"\n    sim {show(y)}"))
    finally:
        if not a.keep:
            shutil.rmtree(tmp, ignore_errors=True)
    return int(bad > 0)


if __name__ == "__main__":
    sys.exit(main())
