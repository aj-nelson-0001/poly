#define _DEFAULT_SOURCE 1
/* Generated from Poly source code. */
#include <stdbool.h>
#include <stdint.h>
#include <inttypes.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>
#include <time.h>

#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

/* One line of stdin as a count, or 0 when the line is empty or not a number. */
int32_t read_prime_count(void) {
    char line[64];
    fputs("How many primes? ", stdout);
    fflush(stdout);
    if (fgets(line, sizeof line, stdin) == NULL) {
        return 0;
    }
    char *end = NULL;
    long value = strtol(line, &end, 10);
    if (end == line || value < 0 || value > 100000000L) {
        return 0;
    }
    return (int32_t)value;
}

int32_t no_print(void) {
    return getenv("NO_PRINT") != NULL;
}

/* Output is collected in one buffer and written with a single `fwrite`,
 * instead of one `printf` (and one write syscall) per prime. Digits are
 * appended by hand, so no formatting call happens per prime. */
static char *g_out;
static size_t g_out_len;
static size_t g_out_cap;

void out_begin(int32_t count) {
    size_t need = (size_t)count * 9 + 64;
    if (need > g_out_cap) {
        char *grown = realloc(g_out, need);
        if (grown == NULL) {
            free(g_out);
            g_out = NULL;
            g_out_cap = 0;
            exit(1);
        }
        g_out = grown;
        g_out_cap = need;
    }
    g_out_len = 0;
}

void out_int(int32_t v) {
    char tmp[12];
    int n = 0;
    uint32_t u = v < 0 ? (uint32_t)(-(int64_t)v) : (uint32_t)v;
    do {
        tmp[n++] = (char)('0' + u % 10);
        u /= 10;
    } while (u != 0);
    if (v < 0) {
        g_out[g_out_len++] = '-';
    }
    while (n != 0) {
        g_out[g_out_len++] = tmp[--n];
    }
    g_out[g_out_len++] = '\n';
}

void out_flush(void) {
    if (g_out_len != 0) {
        fwrite(g_out, 1, g_out_len, stdout);
    }
    fflush(stdout);
    g_out_len = 0;
}

/* (slots + 7) / 8 zero bytes holding one flag per odd number, as a handle. */
uint64_t flags_new(int32_t slots) {
    size_t bytes = ((size_t)slots + 7) / 8;
    if (bytes == 0) {
        bytes = 1;
    }
    unsigned char *flags = calloc(bytes, 1);
    if (flags == NULL) {
        exit(1);
    }
    return (uint64_t)(uintptr_t)flags;
}

bool flags_get(uint64_t flags, int32_t i) {
    const unsigned char *f = (const unsigned char *)(uintptr_t)flags;
    return ((f[i >> 3] >> (i & 7)) & 1u) != 0;
}

int32_t flags_set(uint64_t flags, int32_t i, bool v) {
    unsigned char *f = (unsigned char *)(uintptr_t)flags;
    if (v) {
        f[i >> 3] |= (unsigned char)(1u << (i & 7));
    } else {
        f[i >> 3] &= (unsigned char)~(1u << (i & 7));
    }
    return 0;
}

int32_t flags_free(uint64_t flags) {
    free((void *)(uintptr_t)flags);
    return 0;
}

int32_t upper_bound(int32_t count) {
    int32_t bits = 1;
    int32_t t = count;
    while (t > 1) {
        t = ((((t) == (-2147483647 - 1)) && ((2) == -1)) ? (((-2147483647 - 1))) : ((((t)) / (2))));
        bits = (bits + 1);
    }
    int32_t limit = (count * bits);
    if (limit < 16) {
        limit = 16;
    }
    return limit;
}


uint64_t sieve(int32_t limit) {
    int32_t slots = (((((limit) == (-2147483647 - 1)) && ((2) == -1)) ? (((-2147483647 - 1))) : ((((limit)) / (2)))) + 1);
    uint64_t flags = flags_new(slots);
    int32_t p = 3;
    while ((p * p) <= limit) {
        if (!flags_get(flags, ((((p) == (-2147483647 - 1)) && ((2) == -1)) ? (((-2147483647 - 1))) : ((((p)) / (2)))))) {
            int32_t multiple = (p * p);
            while (multiple <= limit) {
                flags_set(flags, ((((multiple) == (-2147483647 - 1)) && ((2) == -1)) ? (((-2147483647 - 1))) : ((((multiple)) / (2)))), true);
                multiple = (multiple + (2 * p));
            }
        }
        p = (p + 2);
    }
    return flags;
}


int main(void) {
    int32_t count = read_prime_count();
    if (count <= 0) {
        printf("expected a positive number of primes\n");
        return 0;
    }
    int32_t limit = upper_bound(count);
    uint64_t flags = sieve(limit);
    if (no_print() == 0) {
        printf("First primes:\n");
        out_begin(count);
        out_int(2);
        int32_t printed = 1;
        int32_t k = 3;
        while (printed < count) {
            if (!flags_get(flags, ((((k) == (-2147483647 - 1)) && ((2) == -1)) ? (((-2147483647 - 1))) : ((((k)) / (2)))))) {
                out_int(k);
                printed = (printed + 1);
            }
            k = (k + 2);
        }
        out_flush();
    }
    flags_free(flags);
    return 0;
}

