#pragma once
#include <stdint.h>

// Scratch variables in unused upper SRAM (0x1A00..0x1A65), safely above stock .bss end (~0x1398)
// and well below the hardware stack top (0x21FF). Each block is guarded by a 16-bit magic word.
#define S_OVERLOAD_START   (*(volatile uint32_t*)0x1A00)
#define S_OVERLOAD_MAGIC   (*(volatile uint16_t*)0x1A04)
#define S_TIC_MODE         (*(volatile uint8_t*)0x1A06)
#define S_TIC_MODE_MAGIC   (*(volatile uint16_t*)0x1A07)
#define S_CCF_TENTHS       (*(volatile uint16_t*)0x1A0A)
#define S_CCF_LAST_CC      (*(volatile uint8_t*)0x1A0C)
#define S_CCF_MAGIC        (*(volatile uint16_t*)0x1A0E)
#define S_FINAL_TENTHS     (*(volatile uint16_t*)0x1A60)
#define S_FINAL_LAST_CC    (*(volatile uint8_t*)0x1A62)
#define S_FINAL_MAGIC      (*(volatile uint16_t*)0x1A64)

#define TIC_MODE_DISABLED       0
#define TIC_MODE_BOTH           1
#define TIC_MODE_SHED_ONLY      2
#define TIC_MODE_HCHP_ONLY      3
#define TIC_MODE_TELEMETRY_ONLY 4

// Extended smart-meter (Enedis Linky TIC) telemetry in upper SRAM (0x1A10, 60 bytes)
struct TicDomo {
    uint16_t magic;      // Initialization guard (0xD040)
    uint32_t east;       // Standard: EAST (total imported active energy, Wh), 0xFFFFFFFF = not received
    uint32_t eait;       // Standard: EAIT (total exported active energy, Wh), 0xFFFFFFFF = not received
    uint32_t easf01;     // Standard: EASF01 (supplier index 1, Wh)
    uint32_t easf02;     // Standard: EASF02 (supplier index 2, Wh)
    uint32_t base;       // Historic: BASE (Base tariff index, Wh)
    uint32_t hchc;       // Historic: HCHC (Off-peak hours index, Wh)
    uint32_t hchp;       // Historic: HCHP (Peak hours index, Wh)
    uint16_t sinsti;     // Standard: SINSTI (instantaneous exported apparent power, VA), 0xFFFF = not received
    uint16_t irms2;      // Standard: IRMS2 (Phase 2 RMS current, A)
    uint16_t irms3;      // Standard: IRMS3 (Phase 3 RMS current, A)
    uint16_t papp;       // Historic: PAPP (apparent power, VA)
    uint16_t adps;       // Historic: ADPS (subscribed power exceeded threshold, A)
    uint8_t  ntarf;      // Standard: NTARF (current tariff index 1..10), 0xFF = not received
    char     stge[9];    // Standard: STGE (8-char hex status register + '\0')
    char     ltarf[17];  // Standard: LTARF (trimmed tariff label, max 16 chars + '\0')
    char     demain[5];  // Historic: DEMAIN (next-day color for Tempo, max 4 chars + '\0')
    char     ptec_raw[5];// Historic: PTEC (current tariff period code, max 4 chars + '\0')
};

#define S_TIC_DOMO ((volatile TicDomo*)0x1A10)
