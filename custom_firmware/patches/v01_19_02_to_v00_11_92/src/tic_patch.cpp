#include <stdint.h>
#include <avr/pgmspace.h>
#include <avr/io.h>
#include "custom_state.h"

#define G_TIC_CHARGE_ALLOWED   (*(volatile uint8_t*)0x0201)
#define G_TIC_MIN_THRESH_2PT   (*(volatile uint8_t*)0x0202)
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
#define G_TIC_AUTODETECT_ARM   (*(volatile uint8_t*)0x02EF)
#define G_TIC_OK_T2S           (*(volatile uint8_t*)0x02F1)
#define G_TIC_OK_2PT_PWM       (*(volatile uint8_t*)0x02F2)
#define G_IS_MONOPHASE         (*(volatile uint8_t*)0x02FD)
#define G_TIC_OVERLOAD_125PCT  (*(volatile uint8_t*)0x0BEF)
#define G_TIC_IS_HC            (*(volatile uint8_t*)0x0BF0)
#define G_TIC_IS_HP            (*(volatile uint8_t*)0x0BF1)
#define G_TIC_LAST_FRAME_TS    (*(volatile uint32_t*)0x0C37)
#define G_TIC_FRAME_SEEN       (*(volatile uint8_t*)0x0C3B)
#define G_TIC_MODE_BAUD        (*(volatile uint8_t*)0x0C3C)
#define G_HW_HAS_TIC           (*(volatile uint8_t*)0x0CAA)
#define G_TIC_TEST_MODE        (*(volatile uint8_t*)0x0CAB)
#define G_TIC_ENABLED          (*(volatile uint8_t*)0x0CAC)
#define G_TIC_LIMIT_CURRENT    (*(volatile uint8_t*)0x1234)

extern "C" {
    uint8_t sym_fn_1c1c4(uint16_t obj); // Serial3.available
    int16_t sym_fn_1c180(uint16_t obj); // Serial3.read
    int16_t sym_fn_1c47e(uint16_t obj); // SoftwareSerial.available (D10 / PB4)
    int16_t sym_fn_1c4aa(uint16_t obj); // SoftwareSerial.read (D10 / PB4)
    uint32_t millis(void);
    void sym_fn_09afc(void); // gerer_delestage_dynamique_tic
    void tic_parse_hist_extra(const char* label, const char* val);
    void tic_parse_std_group(const char* label, const char* val, uint8_t tic_mode);
    void reset_tic_telemetry_data(void);
    void mark_tic_valid_group_rx(void);
    void check_tic_signal_loss_timeout(void);
    void update_overload_status_custom(bool is_overloaded);
}

static inline uint8_t __attribute__((always_inline)) s3_available(void) { return sym_fn_1c1c4(0x103F); }
static inline int16_t __attribute__((always_inline)) s3_read(void) { return sym_fn_1c180(0x103F); }
static inline uint8_t __attribute__((always_inline)) soft_available(void) { return (uint8_t)sym_fn_1c47e(0x1276); }
static inline int16_t __attribute__((always_inline)) soft_read(void) { return sym_fn_1c4aa(0x1276); }

static inline uint8_t __attribute__((section(".patched_tic"), always_inline)) tic_available(void) {
    return G_HW_HAS_TIC ? s3_available() : soft_available();
}

static inline int16_t __attribute__((section(".patched_tic"), always_inline)) get_measured_current(void) {
    uint32_t u = (*(volatile uint32_t*)0x0C52);
    uint8_t exp = (uint8_t)((u >> 23) & 0xFF);
    if (exp < 127) return 0;
    if (exp > 134) return 63;
    uint8_t shift = 134 - exp;
    uint16_t mant = (uint16_t)(((u >> 16) & 0x7F) | 0x80);
    return (int16_t)(mant >> shift);
}

__attribute__((section(".patched_tic")))
static uint8_t get_tic_mode_local(void) {
    if (S_TIC_MODE_MAGIC != 0xC33C) {
        S_TIC_MODE_MAGIC = 0xC33C;
        S_TIC_MODE = TIC_MODE_BOTH;
    }
    uint8_t m = S_TIC_MODE;
    return (m <= TIC_MODE_TELEMETRY_ONLY) ? m : TIC_MODE_BOTH;
}

__attribute__((section(".patched_tic"), noinline))
static int16_t sw_read_byte_9600(void) {
    uint16_t guard = 20000;
    while ((PINJ & 1) == 0) {
        __builtin_avr_wdr();
        if (--guard == 0) return -1;
    }
    guard = 20000;
    while ((PINJ & 1) != 0) {
        __builtin_avr_wdr();
        if (--guard == 0) return -1;
    }

    uint8_t t0 = TCNT0;

    // Vérification du Start bit à +52 us (13 ticks) pour rejeter les glitches
    uint8_t t_mid_start = t0 + 13;
    while ((int8_t)(TCNT0 - t_mid_start) < 0) {}
    if (PINJ & 1) {
        return -2;
    }

    uint8_t b = 0;
    uint8_t target = t0 + 48; // 104.17 + 88 = 192 us = 48 ticks
    for (uint8_t i = 0; i < 8; i++) {
        while ((int8_t)(TCNT0 - target) < 0) {}
        b >>= 1;
        if (PINJ & 1) b |= 0x80;
        target += 26;
    }

    uint8_t p = b ^ (b >> 4);
    p ^= (p >> 2);
    p ^= (p >> 1);
    if (p & 1) return -2;

    return (int16_t)(b & 0x7F);
}

__attribute__((section(".patched_tic"), noinline))
static int16_t tic_read_byte(uint8_t timeout_ms) {
    if (G_TIC_MODE_BAUD == 0) {
        uint32_t t0 = millis();
        while ((uint32_t)(millis() - t0) < timeout_ms) {
            __builtin_avr_wdr();
            if (G_HW_HAS_TIC != 0) {
                if (s3_available()) {
                    return (int16_t)(s3_read() & 0x7F);
                }
            } else {
                if (soft_available()) {
                    return (int16_t)(soft_read() & 0x7F);
                }
            }
        }
        return -1;
    }
    (void)timeout_ms;
    return sw_read_byte_9600();
}

__attribute__((section(".patched_tic")))
static uint16_t parse_u16(const char* s) {
    while (*s == ' ' || *s == '\t') s++;
    uint16_t val = 0;
    while (*s >= '0' && *s <= '9') {
        val = (val * 10) + (*s - '0');
        s++;
    }
    return val;
}

__attribute__((section(".patched_tic")))
static bool str_contains(const char* ram, const char* flash_sub) {
    while (*ram) {
        const char *h = ram;
        const char *n = flash_sub;
        while (*h) {
            char nc = (char)pgm_read_byte(n);
            if (!nc) return true;
            if (*h != nc) break;
            h++; n++;
        }
        if (pgm_read_byte(n) == '\0') return true;
        ram++;
    }
    return false;
}

__attribute__((section(".patched_tic")))
static bool str_equals(const char* ram, const char* flash_str) {
    while (*ram) {
        char fc = (char)pgm_read_byte(flash_str);
        if (*ram != fc) return false;
        ram++;
        flash_str++;
    }
    return (pgm_read_byte(flash_str) == '\0');
}

extern "C" __attribute__((section(".patched_tic_entry")))
void parse_tic(void) {
    uint8_t tic_mode = get_tic_mode_local();
    if (tic_mode == TIC_MODE_DISABLED && G_TIC_TEST_MODE == 0) {
        if (G_TIC_FRAME_SEEN != 0 || S_TIC_DATA_VALID != 0) {
            reset_tic_telemetry_data();
        }
        G_TIC_IS_HC = 1;
        G_TIC_IS_HP = 0;
        G_TIC_OVERLOAD_125PCT = 0;
        S_OVERLOAD_START = 0;
        G_TIC_LIMIT_CURRENT = 63;
        return;
    }
    if (G_TIC_ENABLED == 0 && G_TIC_TEST_MODE == 0) {
        check_tic_signal_loss_timeout();
        return;
    }
    if (!tic_available()) {
        check_tic_signal_loss_timeout();
        return;
    }

    uint8_t old_ucsr3b = UCSR3B;
    if (G_TIC_MODE_BAUD != 0 && G_HW_HAS_TIC != 0) {
        UCSR3B = old_ucsr3b & (uint8_t)~(1 << RXCIE3);
    }

    char sep = (G_TIC_MODE_BAUD != 0) ? '\t' : ' ';
    uint32_t t_entry = millis();
    uint8_t max_lines = 4;

    while (max_lines-- > 0 && (uint32_t)(millis() - t_entry) < 25) {
        // Synchronisation début de ligne LF (0x0A) ou fin de trame ETX (0x03)
        int16_t b = -1;
        uint8_t sync_tries = 32;
        uint8_t bad_bytes = 0;
        while (sync_tries-- > 0) {
            b = tic_read_byte(15);
            if (b == -1) break;
            if (b == -2) {
                if (++bad_bytes >= 8) { b = -1; break; }
                continue;
            }
            if (b == 0x0A || b == 0x03) break;
        }
        if (b != 0x0A) break;

        // Lecture du groupe complet jusqu'à CR (0x0D)
        char line[48];
        uint8_t len = 0;
        uint8_t abort_frame = 0;
        uint8_t max_chars = 48;
        while (max_chars-- > 0) {
            b = tic_read_byte(15);
            if (b == -1) { abort_frame = 1; break; }
            if (b == -2) { len = 0; break; }
            if (b == 0x0D) break; // Fin de groupe (CR)
            if (b == 0x0A) { len = 0; continue; } // LF parasite, réinitialise
            if (b == 0x03) { abort_frame = 1; break; } // Fin de trame ETX
            if (len < 47) {
                line[len++] = (char)b;
            }
        }
        if (abort_frame) break;
        line[len] = '\0';

        // Longueur minimum pour un groupe valide : "X\tY\tZ" -> 5 octets
        if (len < 5) continue;

        char rx_chk = line[len - 1];
        char last_sep = line[len - 2];
        if (last_sep != sep) continue;

        // Calcul checksum Enedis :
        // - Standard (9600) : somme de line[0] jusqu'au dernier '\t' inclus (len - 1 octets)
        // - Historique (1200) : somme de line[0] jusqu'à la fin de la valeur, SANS le dernier ' ' (len - 2 octets)
        uint8_t sum_len = (G_TIC_MODE_BAUD != 0) ? (len - 1) : (len - 2);
        uint16_t chk_sum = 0;
        for (uint8_t i = 0; i < sum_len; i++) {
            chk_sum += (uint8_t)line[i];
        }
        uint8_t exp_chk = (uint8_t)((chk_sum & 0x3F) + 0x20);
        if (exp_chk != (uint8_t)rx_chk) continue;

        // Marque réception d'un groupe TIC certifié et rafraîchit l'horodatage de fraîcheur
        mark_tic_valid_group_rx();

        // Découpage : efface le dernier séparateur avant checksum
        line[len - 2] = '\0';
        char* label = line;
        char* p1 = 0;

        for (uint8_t i = 0; i < len - 2; i++) {
            if (line[i] == sep) {
                line[i] = '\0';
                p1 = &line[i + 1];
                break;
            }
        }
        if (!p1) continue;

        // En mode Standard uniquement, vérifie si un second '\t' existe (champ horodate intermédiaire)
        char* val = p1;
        if (G_TIC_MODE_BAUD != 0) {
            for (char* p = p1; *p != '\0'; p++) {
                if (*p == '\t') {
                    *p = '\0';
                    val = p + 1;
                    break;
                }
            }
        }

        if (G_TIC_MODE_BAUD == 0) {
            // === MODE HISTORIQUE (1200 bauds) ===
            if (str_equals(label, "ISOUSC")) {
                G_TIC_HIST_ISOUSC = parse_u16(val);
            } else if (str_equals(label, "IINST") || str_equals(label, "IINST1")) {
                G_TIC_HIST_IINST = parse_u16(val);
            } else if (str_equals(label, "IINST2")) {
                G_TIC_HIST_IINST2 = parse_u16(val);
            } else if (str_equals(label, "IINST3")) {
                G_TIC_HIST_IINST3 = parse_u16(val);
            } else if (str_equals(label, "PTEC")) {
                if (tic_mode == TIC_MODE_HCHP_ONLY || tic_mode == TIC_MODE_BOTH) {
                    if (str_contains(val, "HC") || str_contains(val, "CREUS")) {
                        G_TIC_IS_HC = 1; G_TIC_IS_HP = 0;
                    } else {
                        G_TIC_IS_HP = 1; G_TIC_IS_HC = 0;
                    }
                }
                tic_parse_hist_extra(label, val);
            } else {
                tic_parse_hist_extra(label, val);
            }

            if (tic_mode == TIC_MODE_SHED_ONLY || tic_mode == TIC_MODE_BOTH) {
                if (G_TIC_HIST_ISOUSC != 0xFFFF && G_TIC_HIST_ISOUSC > 0) {
                    int16_t dispo = 0;
                    if (G_IS_MONOPHASE != 0) {
                        if (G_TIC_HIST_IINST != 0xFFFF) {
                            dispo = (int16_t)G_TIC_HIST_ISOUSC - (int16_t)G_TIC_HIST_IINST + get_measured_current();
                            if (dispo > (int16_t)G_TIC_HIST_ISOUSC) dispo = (int16_t)G_TIC_HIST_ISOUSC;
                            bool ovld = (G_TIC_HIST_IINST >= (G_TIC_HIST_ISOUSC + (G_TIC_HIST_ISOUSC >> 2)));
                            update_overload_status_custom(ovld);
                        }
                    } else {
                        int16_t d1 = (G_TIC_HIST_IINST != 0xFFFF) ? ((int16_t)G_TIC_HIST_ISOUSC - (int16_t)G_TIC_HIST_IINST) : 32;
                        int16_t d2 = (G_TIC_HIST_IINST2 != 0xFFFF) ? ((int16_t)G_TIC_HIST_ISOUSC - (int16_t)G_TIC_HIST_IINST2) : 32;
                        int16_t d3 = (G_TIC_HIST_IINST3 != 0xFFFF) ? ((int16_t)G_TIC_HIST_ISOUSC - (int16_t)G_TIC_HIST_IINST3) : 32;
                        dispo = d1;
                        if (d2 < dispo) dispo = d2;
                        if (d3 < dispo) dispo = d3;
                    }
                    if (dispo < 0) dispo = 0;
                    if (dispo > 63) dispo = 63;
                    G_TIC_LIMIT_CURRENT = (uint8_t)dispo;
                }
            }
        } else {
            // === MODE STANDARD (9600 bauds) : deporte en .custom_code ===
            tic_parse_std_group(label, val, tic_mode);
        }

        if (tic_mode == TIC_MODE_HCHP_ONLY || tic_mode == TIC_MODE_TELEMETRY_ONLY) {
            G_TIC_LIMIT_CURRENT = 63;
            G_TIC_OVERLOAD_125PCT = 0;
            S_OVERLOAD_START = 0;
        }
        if (tic_mode == TIC_MODE_SHED_ONLY || tic_mode == TIC_MODE_TELEMETRY_ONLY) {
            G_TIC_IS_HC = 1;
            G_TIC_IS_HP = 0;
        }

        if (G_TIC_TEST_MODE == 0) {
            sym_fn_09afc();
        } else {
            G_TIC_OK_2PT_PWM = 1;
            G_TIC_OK_T2S = 1;
        }
    }

    if (G_TIC_MODE_BAUD != 0 && G_HW_HAS_TIC != 0) {
        while (UCSR3A & (1 << RXC3)) {
            volatile uint8_t d = UDR3;
            (void)d;
        }
        while (s3_available()) {
            s3_read();
        }
        UCSR3B = old_ucsr3b;
    }

    check_tic_signal_loss_timeout();
}
