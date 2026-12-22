#include <stdint.h>
#include <avr/io.h>
#include <avr/pgmspace.h>
#include "custom_state.h"

#define CUSTOM_CODE __attribute__((section(".custom_code")))
#define CUSTOM_STR(name, str) static const char name[] __attribute__((section(".progmem.custom"))) = str

#define G_TIC_HIST_IINST3      (*(volatile uint16_t*)0x0203)
#define G_TIC_HIST_IINST2      (*(volatile uint16_t*)0x0205)
#define G_TIC_HIST_IINST       (*(volatile uint16_t*)0x0207)
#define G_TIC_HIST_ISOUSC      (*(volatile uint16_t*)0x0209)
#define G_TIC_STD_URMS3        (*(volatile uint16_t*)0x020B)
#define G_TIC_STD_URMS2        (*(volatile uint16_t*)0x020D)
#define G_TIC_STD_SINST3       (*(volatile uint16_t*)0x020F)
#define G_TIC_STD_SINST2       (*(volatile uint16_t*)0x0211)
#define G_TIC_STD_SINST1       (*(volatile uint16_t*)0x0213)
#define G_TIC_STD_PREF         (*(volatile uint16_t*)0x0215)
#define G_TIC_STD_URMS1        (*(volatile uint16_t*)0x0217)
#define G_TIC_STD_IRMS1        (*(volatile uint16_t*)0x0219)
#define G_FLAG_022F            (*(volatile uint8_t*)0x022F)
#define G_TIC_AUTODETECT_ARM   (*(volatile uint8_t*)0x02EF)
#define G_FLAG_02F7            (*(volatile uint8_t*)0x02F7)
#define G_IS_MONOPHASE         (*(volatile uint8_t*)0x02FD)
#define G_FSM_STATE_0300       (*(volatile uint8_t*)0x0300)
#define G_SUPERVISOR_CCS_032A  (*(volatile uint8_t*)0x032A)
#define G_UPDATE_AUTH_OK_FLAG  (*(volatile uint8_t*)0x0BD6)
#define G_TIC_OVERLOAD_125PCT  (*(volatile uint8_t*)0x0BEF)
#define G_TIC_IS_HC            (*(volatile uint8_t*)0x0BF0)
#define G_TIC_IS_HP            (*(volatile uint8_t*)0x0BF1)
#define G_CABLE_CAPACITY_0BF2  (*(volatile uint8_t*)0x0BF2)
#define G_TIC_LAST_FRAME_TS    (*(volatile uint32_t*)0x0C37)
#define G_TIC_FRAME_SEEN       (*(volatile uint8_t*)0x0C3B)
#define G_TIC_MODE_BAUD        (*(volatile uint8_t*)0x0C3C)
#define G_TOTAL_ENERGY_WH      (*(volatile uint32_t*)0x0C61)
#define G_SESSION_COUNT        (*(volatile uint32_t*)0x0C65)
#define G_TIC_ENABLED          (*(volatile uint8_t*)0x0CAC)
#define G_CP_DIRECT_REQ_0D8B   (*(volatile uint8_t*)0x0D8B)
#define G_BOOTLOADER_ARM_VAL   (*(volatile uint8_t*)0x0D9C)
#define G_MODBUS_LIMIT_FLAG    (*(volatile uint8_t*)0x0DAD)
#define G_DIP_OVERRIDE_0DB0    (*(volatile uint8_t*)0x0DB0)
#define G_FINAL_SETPOINT_CA    (*(volatile uint16_t*)0x0DCB)
#define G_BASE_SETPOINT_CA     (*(volatile uint16_t*)0x0DD5)
#define G_TIC_LIMIT_CURRENT    (*(volatile uint8_t*)0x1234)
#define G_CALENDAR_CC_1235     (*(volatile uint8_t*)0x1235)
#define G_MODBUS_LIMIT_1236    (*(volatile uint8_t*)0x1236)
#define G_DIP_LIMIT_1237       (*(volatile uint8_t*)0x1237)
#define G_SUPERVISOR_CC_1238   (*(volatile uint8_t*)0x1238)
#define G_FINAL_SETPOINT_1239  (*(volatile uint8_t*)0x1239)

// Layout memoire exact d'Arduino String (avr-gcc, WString.h)
struct ArduinoString {
    char* buffer;
    uint16_t capacity;
    uint16_t len;
};

extern "C" {
    uint32_t millis(void);
    void sym_fn_1c716(uint16_t obj, uint8_t c);          // HardwareSerial::write(c) sur Serial1
    void sym_fn_1c808(const ArduinoString* str);         // Serial1.println(const String&)
    void sym_fn_1ca24(uint8_t pin, int16_t value);       // analogWrite(pin, value)
}

CUSTOM_CODE
static void s1_write(char c) {
    sym_fn_1c716(0x10DC, (uint8_t)c);
}

CUSTOM_CODE
static void s1_print_far(uint_farptr_t addr) {
    char c;
    while ((c = (char)pgm_read_byte_far(addr++)) != '\0') {
        s1_write(c);
    }
}

#define PRINT_FAR(sym) s1_print_far(pgm_get_far_address(sym))

CUSTOM_CODE
static void s1_print_u32(uint32_t v) {
    char buf[11];
    uint8_t i = 0;
    if (v == 0) {
        s1_write('0');
        return;
    }
    while (v > 0) {
        buf[i++] = (char)('0' + (v % 10UL));
        v /= 10UL;
    }
    while (i > 0) {
        s1_write(buf[--i]);
    }
}

CUSTOM_CODE
static void s1_print_u16(uint16_t v) {
    s1_print_u32((uint32_t)v);
}

CUSTOM_CODE
static void print_kv16(uint_farptr_t key_addr, uint16_t val) {
    if (val != 0xFFFF) {
        s1_print_far(key_addr);
        s1_print_u16(val);
    }
}

CUSTOM_CODE
static void print_kv32(uint_farptr_t key_addr, uint32_t val) {
    if (val != 0xFFFFFFFFUL) {
        s1_print_far(key_addr);
        s1_print_u32(val);
    }
}

CUSTOM_CODE
static void print_kv_str(uint_farptr_t key_addr, const volatile char* s, uint8_t max_len) {
    if (s[0] != '\0') {
        s1_print_far(key_addr);
        for (uint8_t i = 0; s[i] != '\0' && i < max_len; i++) {
            s1_write(s[i]);
        }
    }
}

CUSTOM_CODE
static uint32_t parse_u32_custom(const char* s) {
    while (*s == ' ' || *s == '\t') s++;
    uint32_t val = 0;
    while (*s >= '0' && *s <= '9') {
        val = (val * 10UL) + (uint32_t)(*s - '0');
        s++;
    }
    return val;
}

CUSTOM_CODE
static bool str_eq_far(const char* ram, uint_farptr_t far_str) {
    uint8_t i = 0;
    while (true) {
        char fc = (char)pgm_read_byte_far(far_str + i);
        if (ram[i] != fc) return false;
        if (fc == '\0') return true;
        i++;
    }
}

CUSTOM_CODE
static bool str_contains_far(const char* ram, uint_farptr_t far_sub) {
    while (*ram) {
        const char* h = ram;
        uint8_t i = 0;
        while (*h) {
            char nc = (char)pgm_read_byte_far(far_sub + i);
            if (!nc) return true;
            if (*h != nc) break;
            h++;
            i++;
        }
        if (pgm_read_byte_far(far_sub + i) == '\0') return true;
        ram++;
    }
    return false;
}

CUSTOM_CODE
static void copy_short_str(volatile char* dst, const char* src, uint8_t max_chars) {
    while (*src == ' ' || *src == '\t') src++;
    uint8_t i = 0;
    while (i < max_chars && src[i] != '\0' && src[i] != ' ' && src[i] != '\t') {
        dst[i] = src[i];
        i++;
    }
    dst[i] = '\0';
}

CUSTOM_CODE
static void copy_trimmed_str(volatile char* dst, const char* src, uint8_t max_chars) {
    while (*src == ' ' || *src == '\t') src++;
    uint8_t i = 0;
    uint8_t last_non_ws = 0;
    while (i < max_chars && src[i] != '\0') {
        dst[i] = src[i];
        if (src[i] != ' ' && src[i] != '\t') {
            last_non_ws = i + 1;
        }
        i++;
    }
    dst[last_non_ws] = '\0';
}

CUSTOM_CODE
static int16_t get_measured_current_custom(void) {
    uint32_t u = (*(volatile uint32_t*)0x0C52);
    uint8_t exp = (uint8_t)((u >> 23) & 0xFF);
    if (exp < 127) return 0;
    if (exp > 134) return 63;
    uint8_t shift = 134 - exp;
    uint16_t mant = (uint16_t)(((u >> 16) & 0x7F) | 0x80);
    return (int16_t)(mant >> shift);
}

extern "C" CUSTOM_CODE
void update_overload_status_custom(bool is_overloaded) {
    if (S_OVERLOAD_MAGIC != 0xB44B) {
        S_OVERLOAD_MAGIC = 0xB44B;
        S_OVERLOAD_START = 0;
    }
    if (is_overloaded) {
        if (S_OVERLOAD_START == 0) {
            S_OVERLOAD_START = millis();
        }
        if ((uint32_t)(millis() - S_OVERLOAD_START) >= 30000UL) {
            G_TIC_OVERLOAD_125PCT = 1;
        } else {
            G_TIC_OVERLOAD_125PCT = 0;
        }
    } else {
        S_OVERLOAD_START = 0;
        G_TIC_OVERLOAD_125PCT = 0;
    }
}

CUSTOM_CODE
static void init_tic_domo_if_needed(void) {
    if (S_TIC_DOMO->magic != 0xD040) {
        S_TIC_DOMO->magic = 0xD040;
        S_TIC_DOMO->east = 0xFFFFFFFFUL;
        S_TIC_DOMO->eait = 0xFFFFFFFFUL;
        S_TIC_DOMO->easf01 = 0xFFFFFFFFUL;
        S_TIC_DOMO->easf02 = 0xFFFFFFFFUL;
        S_TIC_DOMO->base = 0xFFFFFFFFUL;
        S_TIC_DOMO->hchc = 0xFFFFFFFFUL;
        S_TIC_DOMO->hchp = 0xFFFFFFFFUL;
        S_TIC_DOMO->sinsti = 0xFFFF;
        S_TIC_DOMO->irms2 = 0xFFFF;
        S_TIC_DOMO->irms3 = 0xFFFF;
        S_TIC_DOMO->papp = 0xFFFF;
        S_TIC_DOMO->adps = 0xFFFF;
        S_TIC_DOMO->ntarf = 0xFF;
        S_TIC_DOMO->stge[0] = '\0';
        S_TIC_DOMO->ltarf[0] = '\0';
        S_TIC_DOMO->demain[0] = '\0';
        S_TIC_DOMO->ptec_raw[0] = '\0';
    }
}

CUSTOM_CODE
static void clear_tic_sram_cache(void) {
    S_TIC_DATA_VALID  = 0;
    S_OVERLOAD_MAGIC  = 0xB44B;
    S_OVERLOAD_START  = 0;
    G_TIC_HIST_IINST3 = 0xFFFF;
    G_TIC_HIST_IINST2 = 0xFFFF;
    G_TIC_HIST_IINST  = 0xFFFF;
    G_TIC_HIST_ISOUSC = 0xFFFF;
    G_TIC_STD_URMS3   = 0xFFFF;
    G_TIC_STD_URMS2   = 0xFFFF;
    G_TIC_STD_SINST3  = 0xFFFF;
    G_TIC_STD_SINST2  = 0xFFFF;
    G_TIC_STD_SINST1  = 0xFFFF;
    G_TIC_STD_PREF    = 0xFFFF;
    G_TIC_STD_URMS1   = 0xFFFF;
    G_TIC_STD_IRMS1   = 0xFFFF;
    S_TIC_DOMO->magic = 0;
    init_tic_domo_if_needed();
}

extern "C" CUSTOM_CODE
void reset_tic_telemetry_data(void) {
    G_TIC_FRAME_SEEN = 0;
    clear_tic_sram_cache();
}

extern "C" CUSTOM_CODE
void mark_tic_valid_group_rx(void) {
    if (G_TIC_FRAME_SEEN == 0) {
        // Premier groupe certifie depuis le dernier boot/reset (ou apres TICMode:0) :
        // purge tout residu eventuel en SRAM isolee hors-.bss.
        clear_tic_sram_cache();
        G_TIC_FRAME_SEEN = 1;
    }
    S_TIC_DATA_VALID = 1;
    G_TIC_LAST_FRAME_TS = millis();
}

extern "C" CUSTOM_CODE
void check_tic_signal_loss_timeout(void) {
    if (G_TIC_FRAME_SEEN == 0) {
        if (S_TIC_DATA_VALID != 0) {
            clear_tic_sram_cache();
        }
        return;
    }
    if (S_TIC_DATA_VALID != 0 &&
        (uint32_t)(millis() - G_TIC_LAST_FRAME_TS) >= TIC_SIGNAL_LOSS_TIMEOUT_MS) {
        // Signal TIC perdu depuis >= 30 s : reinitialise les registres TIC en SRAM
        // sans toucher G_TIC_FRAME_SEEN (0x0C3B) afin de preserver la gestion native
        // du voyant rouge d'alerte TIC de mainBackgroundProcess (0x14528).
        clear_tic_sram_cache();
    }
}

// Chaines PROGMEM haute (.progmem.custom)
CUSTOM_STR(S_TICINF_PFX, "TICInfo:");
CUSTOM_STR(S_AUCUN,      "AUCUN");
CUSTOM_STR(S_STD,        "STANDARD");
CUSTOM_STR(S_HIST,       "HISTORIQUE");
CUSTOM_STR(S_URMS1,      ";URMS1:");
CUSTOM_STR(S_URMS2,      ";URMS2:");
CUSTOM_STR(S_URMS3,      ";URMS3:");
CUSTOM_STR(S_IRMS1,      ";IRMS1:");
CUSTOM_STR(S_IRMS2,      ";IRMS2:");
CUSTOM_STR(S_IRMS3,      ";IRMS3:");
CUSTOM_STR(S_PREF,       ";PREF:");
CUSTOM_STR(S_SINSTS,     ";SINSTS:");
CUSTOM_STR(S_SINSTS1,    ";SINSTS1:");
CUSTOM_STR(S_SINSTS2,    ";SINSTS2:");
CUSTOM_STR(S_SINSTS3,    ";SINSTS3:");
CUSTOM_STR(S_SINSTI,     ";SINSTI:");
CUSTOM_STR(S_EAST,       ";EAST:");
CUSTOM_STR(S_EAIT,       ";EAIT:");
CUSTOM_STR(S_EASF01,     ";EASF01:");
CUSTOM_STR(S_EASF02,     ";EASF02:");
CUSTOM_STR(S_NTARF,      ";NTARF:");
CUSTOM_STR(S_STGE,       ";STGE:");
CUSTOM_STR(S_LTARF,      ";LTARF:");
CUSTOM_STR(S_IINST,      ";IINST:");
CUSTOM_STR(S_IINST2,     ";IINST2:");
CUSTOM_STR(S_IINST3,     ";IINST3:");
CUSTOM_STR(S_ISOUSC,     ";ISOUSC:");
CUSTOM_STR(S_PAPP,       ";PAPP:");
CUSTOM_STR(S_BASE,       ";BASE:");
CUSTOM_STR(S_HCHC,       ";HCHC:");
CUSTOM_STR(S_HCHP,       ";HCHP:");
CUSTOM_STR(S_ADPS,       ";ADPS:");
CUSTOM_STR(S_DEMAIN,     ";DEMAIN:");
CUSTOM_STR(S_PTEC,       ";PTEC:");
CUSTOM_STR(S_CRLF,       "\r\n");

CUSTOM_STR(S_ABOUT_RESP, "About:Custom FW patch V00.11.92 (based on official V01.19.02) | Author: BolzaW | https://github.com/BolzaW/greenup-flash\r\n");
CUSTOM_STR(S_DEFAULT,    "Default:");

CUSTOM_STR(CMD_TICINF,        "TICInfo?");
CUSTOM_STR(CMD_ABOUT,         "About?");
CUSTOM_STR(CMD_TICMODE_Q,     "TICMode?");
CUSTOM_STR(CMD_TICMODE_S,     "TICMode:");
CUSTOM_STR(CMD_SESSION_CNT_Q, "SessionCount?");
CUSTOM_STR(CMD_TOTAL_NRJ_Q,   "TotalEnergy?");
CUSTOM_STR(S_TICMODE_PFX,     "TICMode:");
CUSTOM_STR(S_TICMODE_NOK,     "TICMode:NOK\r\n");
CUSTOM_STR(S_SESSION_CNT_PFX, "SessionCount:");
CUSTOM_STR(S_TOTAL_NRJ_PFX,   "TotalEnergy:");
CUSTOM_STR(S_UPDATE_OK,  "UpdateCodeOK\r\n");
CUSTOM_STR(S_UPDATE_NOK, "UpdateCodeNOK\r\n");
CUSTOM_STR(S_CC_PFX,     "CC:");
CUSTOM_STR(S_CC_NOK,     "CC:NOK\r\n");

// Labels TIC pour comparaison rapide
CUSTOM_STR(L_PREF,   "PREF");
CUSTOM_STR(L_PCOUP,  "PCOUP");
CUSTOM_STR(L_URMS1,  "URMS1");
CUSTOM_STR(L_URMS2,  "URMS2");
CUSTOM_STR(L_URMS3,  "URMS3");
CUSTOM_STR(L_IRMS1,  "IRMS1");
CUSTOM_STR(L_IRMS2,  "IRMS2");
CUSTOM_STR(L_IRMS3,  "IRMS3");
CUSTOM_STR(L_SINSTS, "SINSTS");
CUSTOM_STR(L_SINSTS1,"SINSTS1");
CUSTOM_STR(L_SINST1, "SINST1");
CUSTOM_STR(L_SINSTS2,"SINSTS2");
CUSTOM_STR(L_SINST2, "SINST2");
CUSTOM_STR(L_SINSTS3,"SINSTS3");
CUSTOM_STR(L_SINST3, "SINST3");
CUSTOM_STR(L_SINSTI, "SINSTI");
CUSTOM_STR(L_EAST,   "EAST");
CUSTOM_STR(L_EAIT,   "EAIT");
CUSTOM_STR(L_EASF01, "EASF01");
CUSTOM_STR(L_EASF02, "EASF02");
CUSTOM_STR(L_NTARF,  "NTARF");
CUSTOM_STR(L_STGE,   "STGE");
CUSTOM_STR(L_LTARF,  "LTARF");
CUSTOM_STR(L_CREUS,  "CREUS");
CUSTOM_STR(L_SP_HC,  " HC");
CUSTOM_STR(L_HC,     "HC");
CUSTOM_STR(L_PAPP,   "PAPP");
CUSTOM_STR(L_PTEC,   "PTEC");
CUSTOM_STR(L_BASE,   "BASE");
CUSTOM_STR(L_HCHC,   "HCHC");
CUSTOM_STR(L_HCHP,   "HCHP");
CUSTOM_STR(L_ADPS,   "ADPS");
CUSTOM_STR(L_DEMAIN, "DEMAIN");

extern "C" CUSTOM_CODE
void tic_parse_hist_extra(const char* label, const char* val) {
    init_tic_domo_if_needed();
    char c0 = label[0];
    if (c0 == 'P') {
        if (str_eq_far(label, pgm_get_far_address(L_PAPP))) {
            S_TIC_DOMO->papp = (uint16_t)parse_u32_custom(val);
        } else if (str_eq_far(label, pgm_get_far_address(L_PTEC))) {
            copy_short_str(S_TIC_DOMO->ptec_raw, val, 4);
        }
    } else if (c0 == 'B') {
        if (str_eq_far(label, pgm_get_far_address(L_BASE))) {
            S_TIC_DOMO->base = parse_u32_custom(val);
        }
    } else if (c0 == 'H') {
        if (str_eq_far(label, pgm_get_far_address(L_HCHC))) {
            S_TIC_DOMO->hchc = parse_u32_custom(val);
        } else if (str_eq_far(label, pgm_get_far_address(L_HCHP))) {
            S_TIC_DOMO->hchp = parse_u32_custom(val);
        }
    } else if (c0 == 'A') {
        if (str_eq_far(label, pgm_get_far_address(L_ADPS))) {
            S_TIC_DOMO->adps = (uint16_t)parse_u32_custom(val);
        }
    } else if (c0 == 'D') {
        if (str_eq_far(label, pgm_get_far_address(L_DEMAIN))) {
            copy_short_str(S_TIC_DOMO->demain, val, 4);
        }
    }
}

extern "C" CUSTOM_CODE
void tic_parse_std_group(const char* label, const char* val, uint8_t tic_mode) {
    init_tic_domo_if_needed();
    char c0 = label[0];
    if (c0 == 'P') {
        if (str_eq_far(label, pgm_get_far_address(L_PREF)) ||
            str_eq_far(label, pgm_get_far_address(L_PCOUP))) {
            G_TIC_STD_PREF = (uint16_t)parse_u32_custom(val);
        }
    } else if (c0 == 'U') {
        if (str_eq_far(label, pgm_get_far_address(L_URMS1))) {
            G_TIC_STD_URMS1 = (uint16_t)parse_u32_custom(val);
        } else if (str_eq_far(label, pgm_get_far_address(L_URMS2))) {
            G_TIC_STD_URMS2 = (uint16_t)parse_u32_custom(val);
        } else if (str_eq_far(label, pgm_get_far_address(L_URMS3))) {
            G_TIC_STD_URMS3 = (uint16_t)parse_u32_custom(val);
        }
    } else if (c0 == 'I') {
        if (str_eq_far(label, pgm_get_far_address(L_IRMS1))) {
            G_TIC_STD_IRMS1 = (uint16_t)parse_u32_custom(val);
        } else if (str_eq_far(label, pgm_get_far_address(L_IRMS2))) {
            S_TIC_DOMO->irms2 = (uint16_t)parse_u32_custom(val);
        } else if (str_eq_far(label, pgm_get_far_address(L_IRMS3))) {
            S_TIC_DOMO->irms3 = (uint16_t)parse_u32_custom(val);
        }
    } else if (c0 == 'S') {
        if (str_eq_far(label, pgm_get_far_address(L_SINSTS)) ||
            str_eq_far(label, pgm_get_far_address(L_SINSTS1)) ||
            str_eq_far(label, pgm_get_far_address(L_SINST1))) {
            G_TIC_STD_SINST1 = (uint16_t)parse_u32_custom(val);
        } else if (str_eq_far(label, pgm_get_far_address(L_SINSTS2)) ||
                   str_eq_far(label, pgm_get_far_address(L_SINST2))) {
            G_TIC_STD_SINST2 = (uint16_t)parse_u32_custom(val);
        } else if (str_eq_far(label, pgm_get_far_address(L_SINSTS3)) ||
                   str_eq_far(label, pgm_get_far_address(L_SINST3))) {
            G_TIC_STD_SINST3 = (uint16_t)parse_u32_custom(val);
        } else if (str_eq_far(label, pgm_get_far_address(L_SINSTI))) {
            S_TIC_DOMO->sinsti = (uint16_t)parse_u32_custom(val);
        } else if (str_eq_far(label, pgm_get_far_address(L_STGE))) {
            copy_short_str(S_TIC_DOMO->stge, val, 8);
        }
    } else if (c0 == 'E') {
        if (str_eq_far(label, pgm_get_far_address(L_EAST))) {
            S_TIC_DOMO->east = parse_u32_custom(val);
        } else if (str_eq_far(label, pgm_get_far_address(L_EAIT))) {
            S_TIC_DOMO->eait = parse_u32_custom(val);
        } else if (str_eq_far(label, pgm_get_far_address(L_EASF01))) {
            S_TIC_DOMO->easf01 = parse_u32_custom(val);
        } else if (str_eq_far(label, pgm_get_far_address(L_EASF02))) {
            S_TIC_DOMO->easf02 = parse_u32_custom(val);
        }
    } else if (c0 == 'N') {
        if (str_eq_far(label, pgm_get_far_address(L_NTARF))) {
            S_TIC_DOMO->ntarf = (uint8_t)parse_u32_custom(val);
        }
    } else if (c0 == 'L') {
        if (str_eq_far(label, pgm_get_far_address(L_LTARF))) {
            copy_trimmed_str(S_TIC_DOMO->ltarf, val, 16);
            if (tic_mode == TIC_MODE_HCHP_ONLY || tic_mode == TIC_MODE_BOTH) {
                if (str_contains_far(val, pgm_get_far_address(L_CREUS)) ||
                    str_contains_far(val, pgm_get_far_address(L_SP_HC)) ||
                    str_eq_far(val, pgm_get_far_address(L_HC))) {
                    G_TIC_IS_HC = 1; G_TIC_IS_HP = 0;
                } else {
                    G_TIC_IS_HP = 1; G_TIC_IS_HC = 0;
                }
            }
        }
    }

    if (tic_mode == TIC_MODE_SHED_ONLY || tic_mode == TIC_MODE_BOTH) {
        if (G_TIC_STD_PREF != 0xFFFF && G_TIC_STD_PREF > 0) {
            int16_t dispo = 0;
            if (G_IS_MONOPHASE != 0) {
                uint16_t u = (G_TIC_STD_URMS1 >= 180 && G_TIC_STD_URMS1 <= 260) ? G_TIC_STD_URMS1 : 230;
                uint16_t i_max = (uint16_t)(((uint32_t)G_TIC_STD_PREF * 1000UL) / u);
                uint16_t i_cur = (G_TIC_STD_IRMS1 != 0xFFFF) ? G_TIC_STD_IRMS1 : ((G_TIC_STD_SINST1 != 0xFFFF && G_TIC_STD_SINST1 > 0) ? (G_TIC_STD_SINST1 / u) : 0);
                dispo = (int16_t)i_max - (int16_t)i_cur + get_measured_current_custom();
                if (dispo > (int16_t)i_max) dispo = (int16_t)i_max;
                bool ovld = (i_cur >= (uint16_t)(((uint32_t)G_TIC_STD_PREF * 1250UL) / u));
                update_overload_status_custom(ovld);
            } else {
                uint32_t pref_p = ((uint32_t)G_TIC_STD_PREF * 1000UL) / 3UL;
                uint16_t u_arr[3] = { G_TIC_STD_URMS1, G_TIC_STD_URMS2, G_TIC_STD_URMS3 };
                uint16_t s_arr[3] = { G_TIC_STD_SINST1, G_TIC_STD_SINST2, G_TIC_STD_SINST3 };
                dispo = 63;
                for (uint8_t ph = 0; ph < 3; ph++) {
                    uint16_t u = (u_arr[ph] >= 180 && u_arr[ph] <= 260) ? u_arr[ph] : 230;
                    uint16_t ic = (s_arr[ph] != 0xFFFF && s_arr[ph] > 0) ? (s_arr[ph] / u) : 0;
                    int16_t d = (int16_t)(pref_p / u) - (int16_t)ic;
                    if (d < dispo) dispo = d;
                }
            }
            if (dispo < 0) dispo = 0;
            if (dispo > 63) dispo = 63;
            G_TIC_LIMIT_CURRENT = (uint8_t)dispo;
        }
    }
}

CUSTOM_CODE
static uint8_t get_tic_mode(void) {
    if (S_TIC_MODE_MAGIC != 0xC33C) {
        S_TIC_MODE_MAGIC = 0xC33C;
        S_TIC_MODE = TIC_MODE_BOTH;
    }
    uint8_t m = S_TIC_MODE;
    return (m <= TIC_MODE_TELEMETRY_ONLY) ? m : TIC_MODE_BOTH;
}

CUSTOM_CODE
static void apply_tic_mode_effects(uint8_t mode) {
    if (mode == TIC_MODE_DISABLED) {
        reset_tic_telemetry_data();
    }
    if (mode == TIC_MODE_DISABLED || mode == TIC_MODE_HCHP_ONLY || mode == TIC_MODE_TELEMETRY_ONLY) {
        G_TIC_LIMIT_CURRENT = 63;
        G_TIC_OVERLOAD_125PCT = 0;
        S_OVERLOAD_START = 0;
    }
    if (mode == TIC_MODE_DISABLED || mode == TIC_MODE_SHED_ONLY || mode == TIC_MODE_TELEMETRY_ONLY) {
        G_TIC_IS_HC = 1;
        G_TIC_IS_HP = 0;
    }
}

CUSTOM_CODE
static void set_tic_mode(uint8_t mode) {
    S_TIC_MODE_MAGIC = 0xC33C;
    S_TIC_MODE = mode;
    apply_tic_mode_effects(mode);
}

CUSTOM_CODE
static void print_tic_telemetry(void) {
    check_tic_signal_loss_timeout();
    init_tic_domo_if_needed();
    PRINT_FAR(S_TICINF_PFX);

    if (S_TIC_DATA_VALID == 0 || get_tic_mode() == TIC_MODE_DISABLED) {
        PRINT_FAR(S_AUCUN);
        PRINT_FAR(S_CRLF);
        return;
    }

    if (G_TIC_MODE_BAUD != 0) {
        PRINT_FAR(S_STD);
        print_kv16(pgm_get_far_address(S_URMS1),  G_TIC_STD_URMS1);
        print_kv16(pgm_get_far_address(S_URMS2),  G_TIC_STD_URMS2);
        print_kv16(pgm_get_far_address(S_URMS3),  G_TIC_STD_URMS3);
        print_kv16(pgm_get_far_address(S_IRMS1),  G_TIC_STD_IRMS1);
        print_kv16(pgm_get_far_address(S_IRMS2),  S_TIC_DOMO->irms2);
        print_kv16(pgm_get_far_address(S_IRMS3),  S_TIC_DOMO->irms3);
        print_kv16(pgm_get_far_address(S_PREF),   G_TIC_STD_PREF);
        if (G_TIC_STD_SINST2 == 0xFFFF && G_TIC_STD_SINST3 == 0xFFFF) {
            print_kv16(pgm_get_far_address(S_SINSTS), G_TIC_STD_SINST1);
        } else {
            print_kv16(pgm_get_far_address(S_SINSTS1), G_TIC_STD_SINST1);
            print_kv16(pgm_get_far_address(S_SINSTS2), G_TIC_STD_SINST2);
            print_kv16(pgm_get_far_address(S_SINSTS3), G_TIC_STD_SINST3);
        }
        print_kv16(pgm_get_far_address(S_SINSTI), S_TIC_DOMO->sinsti);
        print_kv32(pgm_get_far_address(S_EAST),   S_TIC_DOMO->east);
        print_kv32(pgm_get_far_address(S_EAIT),   S_TIC_DOMO->eait);
        print_kv32(pgm_get_far_address(S_EASF01), S_TIC_DOMO->easf01);
        print_kv32(pgm_get_far_address(S_EASF02), S_TIC_DOMO->easf02);
        if (S_TIC_DOMO->ntarf != 0xFF) {
            PRINT_FAR(S_NTARF);
            s1_print_u16(S_TIC_DOMO->ntarf);
        }
        print_kv_str(pgm_get_far_address(S_STGE),  S_TIC_DOMO->stge, 8);
        print_kv_str(pgm_get_far_address(S_LTARF), S_TIC_DOMO->ltarf, 16);
    } else {
        PRINT_FAR(S_HIST);
        print_kv16(pgm_get_far_address(S_IINST),  G_TIC_HIST_IINST);
        print_kv16(pgm_get_far_address(S_IINST2), G_TIC_HIST_IINST2);
        print_kv16(pgm_get_far_address(S_IINST3), G_TIC_HIST_IINST3);
        print_kv16(pgm_get_far_address(S_ISOUSC), G_TIC_HIST_ISOUSC);
        print_kv16(pgm_get_far_address(S_PAPP),   S_TIC_DOMO->papp);
        print_kv32(pgm_get_far_address(S_BASE),   S_TIC_DOMO->base);
        print_kv32(pgm_get_far_address(S_HCHC),   S_TIC_DOMO->hchc);
        print_kv32(pgm_get_far_address(S_HCHP),   S_TIC_DOMO->hchp);
        print_kv16(pgm_get_far_address(S_ADPS),   S_TIC_DOMO->adps);
        print_kv_str(pgm_get_far_address(S_DEMAIN), S_TIC_DOMO->demain, 4);
        print_kv_str(pgm_get_far_address(S_PTEC),   S_TIC_DOMO->ptec_raw, 4);
    }

    PRINT_FAR(S_CRLF);
}

CUSTOM_CODE
static bool is_cmd_end(const char* buf, uint16_t len, uint16_t idx) {
    if (idx == len) return true;
    char c = buf[idx];
    return (c == '\0' || c == '\r' || c == '\n' || c == '*');
}

CUSTOM_CODE
static bool cmd_is_exact(const char* buf, uint16_t len, uint_farptr_t cmd_addr) {
    if (!buf) return false;
    uint16_t i = 0;
    while (true) {
        char fc = (char)pgm_read_byte_far(cmd_addr + i);
        if (fc == '\0') {
            return is_cmd_end(buf, len, i);
        }
        if (i >= len || buf[i] != fc) return false;
        i++;
    }
}

CUSTOM_CODE
static int16_t cmd_starts_with(const char* buf, uint16_t len, uint_farptr_t pfx_addr) {
    if (!buf) return -1;
    uint16_t i = 0;
    while (true) {
        char fc = (char)pgm_read_byte_far(pfx_addr + i);
        if (fc == '\0') return (int16_t)i;
        if (i >= len || buf[i] != fc) return -1;
        i++;
    }
}

CUSTOM_CODE
static void sync_ccf_from_legacy_if_changed(void) {
    uint8_t cur_cc = G_SUPERVISOR_CC_1238;
    if (S_CCF_MAGIC != 0xF11F) {
        S_CCF_MAGIC = 0xF11F;
        S_CCF_LAST_CC = cur_cc;
        S_CCF_TENTHS = (uint16_t)cur_cc * 10U;
    } else if (cur_cc != S_CCF_LAST_CC) {
        S_CCF_LAST_CC = cur_cc;
        S_CCF_TENTHS = (uint16_t)cur_cc * 10U;
    }
}

CUSTOM_CODE
static uint16_t get_supervisor_cc_tenths(void) {
    sync_ccf_from_legacy_if_changed();
    return S_CCF_TENTHS;
}

CUSTOM_CODE
static void set_supervisor_cc_tenths(uint16_t tenths) {
    uint8_t rounded = (uint8_t)((tenths + 5U) / 10U);
    G_SUPERVISOR_CC_1238 = rounded;
    S_CCF_MAGIC = 0xF11F;
    S_CCF_LAST_CC = rounded;
    S_CCF_TENTHS = tenths;
}

CUSTOM_CODE
static void print_cc_tenths(uint16_t tenths) {
    uint16_t whole = tenths / 10U;
    uint8_t frac = (uint8_t)(tenths % 10U);
    if (whole < 10U) s1_write('0');
    s1_print_u16(whole);
    if (frac != 0U) {
        s1_write('.');
        s1_write((char)('0' + frac));
    }
}

CUSTOM_CODE
static uint16_t get_final_cc_tenths(void) {
    uint8_t cur = G_FINAL_SETPOINT_1239;
    if (S_FINAL_MAGIC == 0xF22F && S_FINAL_LAST_CC == cur) {
        return S_FINAL_TENTHS;
    }
    return (uint16_t)cur * 10U;
}

extern "C" CUSTOM_CODE
void custom_print_final_cc(void) {
    PRINT_FAR(S_CC_PFX);
    print_cc_tenths(get_final_cc_tenths());
    PRINT_FAR(S_CRLF);
}

extern "C" CUSTOM_CODE
void custom_handle_cc_query(void) {
    uint16_t tenths = (G_FINAL_SETPOINT_1239 == 0)
                      ? ((uint16_t)G_SUPERVISOR_CCS_032A * 10U)
                      : get_final_cc_tenths();
    PRINT_FAR(S_CC_PFX);
    print_cc_tenths(tenths);
    PRINT_FAR(S_CRLF);
}

// Parse souple : "6", "06", "6.0", "06.0", "6,0", "06,5", etc.
CUSTOM_CODE
static bool parse_tenths_flexible(const char* buf, uint16_t start, uint16_t len, uint16_t* out_tenths) {
    if (!buf) return false;
    uint16_t i = start;
    while (i < len && buf[i] == ' ') i++;
    if (i >= len || buf[i] < '0' || buf[i] > '9') return false;

    uint16_t whole = 0;
    while (i < len && buf[i] >= '0' && buf[i] <= '9') {
        whole = whole * 10U + (uint16_t)(buf[i] - '0');
        if (whole > 63U) return false;
        i++;
    }

    uint8_t frac = 0;
    if (!is_cmd_end(buf, len, i)) {
        if (buf[i] != '.' && buf[i] != ',') return false;
        i++;
        if (i >= len || buf[i] < '0' || buf[i] > '9') return false;
        frac = (uint8_t)(buf[i] - '0');
        i++;
        while (i < len && buf[i] >= '0' && buf[i] <= '9') i++;
        while (i < len && buf[i] == ' ') i++;
        if (!is_cmd_end(buf, len, i)) return false;
    }

    uint16_t tenths = whole * 10U + frac;
    if (tenths > 630U) return false;
    *out_tenths = tenths;
    return true;
}

extern "C" CUSTOM_CODE
uint16_t custom_calc_setpoint_and_pwm(void) {
    uint16_t min_base = (G_SUPERVISOR_CCS_032A < G_CABLE_CAPACITY_0BF2)
                        ? G_SUPERVISOR_CCS_032A
                        : G_CABLE_CAPACITY_0BF2;
    uint16_t current_t = min_base * 10U;
    G_BASE_SETPOINT_CA = current_t * 10U;

    if (G_CP_DIRECT_REQ_0D8B != 0) {
        if (current_t > 160U) {
            current_t = 160U;
        }
        G_BASE_SETPOINT_CA = current_t * 10U;
    }

    if (G_TIC_ENABLED != 0) {
        uint16_t tic_t = (uint16_t)G_TIC_LIMIT_CURRENT * 10U;
        if (tic_t < current_t) current_t = tic_t;
    }

    if (G_DIP_OVERRIDE_0DB0 == 0) {
        uint16_t dip_t = (uint16_t)G_DIP_LIMIT_1237 * 10U;
        if (dip_t < current_t) current_t = dip_t;
        if (G_MODBUS_LIMIT_FLAG != 0) {
            uint16_t mb_t = (uint16_t)G_MODBUS_LIMIT_1236 * 10U;
            if (mb_t < current_t) current_t = mb_t;
        }
    } else {
        uint16_t cal_t = (uint16_t)G_CALENDAR_CC_1235 * 10U;
        uint16_t sup_t = get_supervisor_cc_tenths();
        uint16_t m_t = (cal_t < sup_t) ? cal_t : sup_t;
        if (m_t < current_t) current_t = m_t;
    }

    uint8_t final_int = (uint8_t)((current_t + 5U) / 10U);
    G_FINAL_SETPOINT_1239 = final_int;
    S_FINAL_MAGIC = 0xF22F;
    S_FINAL_LAST_CC = final_int;
    S_FINAL_TENTHS = current_t;
    G_FINAL_SETPOINT_CA = current_t * 10U;
    G_FLAG_02F7 = 0;

    // Publication CC:xx (entier 2 chiffres min) ou CC:xx.y (si decimale non nulle)
    PRINT_FAR(S_CC_PFX);
    print_cc_tenths(current_t);
    PRINT_FAR(S_CRLF);

    // Timer3 en Fast PWM 16-bit (TOP = ICR3 = 1999, prescaler 8 -> 1000 Hz exact)
    if (ICR3 != 1999) {
        TCCR3B &= (uint8_t)~0x07;
        TCCR3A = 0xB2;
        ICR3 = 1999;
        TCNT3 = 0;
        TCCR3B = 0x1A;
    }

    // Plancher normatif IEC 61851-1 : 6.0 A (10% = 200/2000) en mono et triphase
    uint32_t ocr = ((uint32_t)current_t * 2000UL + 300UL) / 600UL;
    if (ocr < 200UL) ocr = 200UL;
    if (ocr > 1999UL) ocr = 1999UL;
    if (ocr == 255UL) ocr = 256UL; // Evite le cas special HIGH de analogWrite(5, 255)
    return (uint16_t)ocr;
}

extern "C" CUSTOM_CODE
void custom_handle_cc_set(const ArduinoString* line) {
    const char* buf = line ? line->buffer : 0;
    uint16_t len = line ? line->len : 0;
    uint16_t tenths = 0;
    if (parse_tenths_flexible(buf, 3U, len, &tenths)) {
        set_supervisor_cc_tenths(tenths);
        uint8_t st = G_FSM_STATE_0300;
        if ((uint8_t)(st - 'C') < 3 || st == 'I') {
            sym_fn_1ca24(5, (int16_t)custom_calc_setpoint_and_pwm());
        } else {
            PRINT_FAR(S_CC_PFX);
            print_cc_tenths(tenths);
            PRINT_FAR(S_CRLF);
        }
    } else {
        PRINT_FAR(S_CC_NOK);
    }
}

extern "C" CUSTOM_CODE
void dispatch_custom_cmd(const ArduinoString* line) {
    const char* buf = line ? line->buffer : 0;
    uint16_t len = line ? line->len : 0;

    if (cmd_is_exact(buf, len, pgm_get_far_address(CMD_TICINF))) {
        print_tic_telemetry();
        return;
    }

    if (cmd_is_exact(buf, len, pgm_get_far_address(CMD_ABOUT))) {
        PRINT_FAR(S_ABOUT_RESP);
        return;
    }

    if (cmd_is_exact(buf, len, pgm_get_far_address(CMD_TICMODE_Q))) {
        PRINT_FAR(S_TICMODE_PFX);
        s1_write((char)('0' + get_tic_mode()));
        PRINT_FAR(S_CRLF);
        return;
    }

    if (cmd_is_exact(buf, len, pgm_get_far_address(CMD_SESSION_CNT_Q))) {
        uint32_t cnt = G_SESSION_COUNT;
        if (cnt == 0xFFFFFFFFUL) cnt = 0UL;
        PRINT_FAR(S_SESSION_CNT_PFX);
        s1_print_u32(cnt);
        PRINT_FAR(S_CRLF);
        return;
    }

    if (cmd_is_exact(buf, len, pgm_get_far_address(CMD_TOTAL_NRJ_Q))) {
        uint32_t wh = G_TOTAL_ENERGY_WH;
        if (wh == 0xFFFFFFFFUL) wh = 0UL;
        PRINT_FAR(S_TOTAL_NRJ_PFX);
        s1_print_u32(wh);
        PRINT_FAR(S_CRLF);
        return;
    }

    int16_t arg_idx = cmd_starts_with(buf, len, pgm_get_far_address(CMD_TICMODE_S));
    if (arg_idx >= 0) {
        uint16_t idx = (uint16_t)arg_idx;
        if (idx < len && buf[idx] >= '0' && buf[idx] <= '4' && is_cmd_end(buf, len, idx + 1)) {
            uint8_t mode = (uint8_t)(buf[idx] - '0');
            set_tic_mode(mode);
            PRINT_FAR(S_TICMODE_PFX);
            s1_write((char)('0' + mode));
            PRINT_FAR(S_CRLF);
        } else {
            PRINT_FAR(S_TICMODE_NOK);
        }
        return;
    }

    // Fallback d'origine : "Default:" + line
    PRINT_FAR(S_DEFAULT);
    if (line) {
        sym_fn_1c808(line);
    } else {
        PRINT_FAR(S_CRLF);
    }
}

extern "C" CUSTOM_CODE
uint16_t custom_refresh_10s(void) {
    check_tic_signal_loss_timeout();
    uint8_t mode = get_tic_mode();
    apply_tic_mode_effects(mode);
    return custom_calc_setpoint_and_pwm();
}

extern "C" CUSTOM_CODE
void check_update_auth_5dig(const ArduinoString* line) {
    const char* buf = line ? line->buffer : 0;
    uint16_t len = line ? line->len : 0;
    bool valid = (buf != 0 && len >= 16);
    if (valid) {
        for (uint16_t i = 11; i < 16; i++) {
            if (buf[i] < '0' || buf[i] > '9') {
                valid = false;
                break;
            }
        }
        if (valid && !is_cmd_end(buf, len, 16)) {
            valid = false;
        }
    }

    if (valid) {
        G_BOOTLOADER_ARM_VAL = 0x11;
        G_UPDATE_AUTH_OK_FLAG = 1;
        PRINT_FAR(S_UPDATE_OK);
    } else {
        G_UPDATE_AUTH_OK_FLAG = 0;
        PRINT_FAR(S_UPDATE_NOK);
    }
}
