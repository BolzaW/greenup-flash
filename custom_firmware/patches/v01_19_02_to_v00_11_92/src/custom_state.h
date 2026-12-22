#pragma once
#include <stdint.h>

// Variables scratch en SRAM isolee (0x1398..0x13FE, reservee 0x1398..0x13FF)
// Strictement apres .bss d'origine (fin 0x1397) et avant __malloc_heap_start (decale a 0x1400)
#define S_OVERLOAD_START   (*(volatile uint32_t*)0x1398)
#define S_OVERLOAD_MAGIC   (*(volatile uint16_t*)0x139C)
#define S_TIC_MODE         (*(volatile uint8_t*)0x139E)
#define S_TIC_MODE_MAGIC   (*(volatile uint16_t*)0x139F)
#define S_CCF_TENTHS       (*(volatile uint16_t*)0x13A2)
#define S_CCF_LAST_CC      (*(volatile uint8_t*)0x13A4)
#define S_CCF_MAGIC        (*(volatile uint16_t*)0x13A6)
#define S_FINAL_TENTHS     (*(volatile uint16_t*)0x13F8)
#define S_FINAL_LAST_CC    (*(volatile uint8_t*)0x13FA)
#define S_FINAL_MAGIC      (*(volatile uint16_t*)0x13FC)
#define S_TIC_DATA_VALID   (*(volatile uint8_t*)0x13FE)

// Delai de grace avant purge des donnees TIC en SRAM en cas de perte du signal (30 s)
#define TIC_SIGNAL_LOSS_TIMEOUT_MS 30000UL

#define TIC_MODE_DISABLED       0
#define TIC_MODE_BOTH           1
#define TIC_MODE_SHED_ONLY      2
#define TIC_MODE_HCHP_ONLY      3
#define TIC_MODE_TELEMETRY_ONLY 4

// Donnees TIC domotiques etendues en SRAM isolee (0x13A8..0x13F4, 77 octets)
struct TicDomo {
    uint16_t magic;      // 0xD040
    uint32_t east;       // Standard: EAST (Wh soutire total), 0xFFFFFFFF = non recu
    uint32_t eait;       // Standard: EAIT (Wh injecte total), 0xFFFFFFFF = non recu
    uint32_t easf01;     // Standard: EASF01 (Wh)
    uint32_t easf02;     // Standard: EASF02 (Wh)
    uint32_t base;       // Historique: BASE (Wh)
    uint32_t hchc;       // Historique: HCHC (Wh)
    uint32_t hchp;       // Historique: HCHP (Wh)
    uint16_t sinsti;     // Standard: SINSTI (VA injecte), 0xFFFF = non recu
    uint16_t irms2;      // Standard: IRMS2 (A)
    uint16_t irms3;      // Standard: IRMS3 (A)
    uint16_t papp;       // Historique: PAPP (VA)
    uint16_t adps;       // Historique: ADPS (A)
    uint8_t  ntarf;      // Standard: NTARF (1..10), 0xFF = non recu
    char     stge[9];    // Standard: STGE (8 chars hex + '\0')
    char     ltarf[17];  // Standard: LTARF (16 chars max trimmes + '\0')
    char     demain[5];  // Historique: DEMAIN (4 chars + '\0')
    char     ptec_raw[5];// Historique: PTEC brut (4 chars + '\0')
};

#define S_TIC_DOMO ((volatile TicDomo*)0x13A8)
static_assert(0x13A8 + sizeof(TicDomo) <= 0x13F8, "TicDomo overflows isolated SRAM window before S_FINAL_*");
