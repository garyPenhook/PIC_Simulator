; Probe: CPUDOZE = VAL (DOZEN set, ratio from DOZE<2:0>), then eight NOPs and a 2-cycle GOTO. The cycle count at `done`
; shows what the CPU spends per instruction in Doze (instructions NOPN, and `bra` taking two cycles).
#include <xc.inc>
PSECT resetVec,class=CODE,reloc=2,delta=2
    goto start
PSECT intVec,class=CODE,reloc=2,delta=2
    retfie
PSECT code,class=CODE,reloc=2,delta=2
start:
    movlb 0
    banksel(CPUDOZE)
    movlw VAL
    movwf CPUDOZE&0x7F
    nop
    nop
    nop
    nop
    bra nxt
nxt:
    nop
    nop
done:
    nop
    goto done
END
