/* Formateador de f64 con la representacion corta de Python (repr).
   fmt_real(bits, out) escribe el texto en out y devuelve el largo.
   Estrategia: la precision minima se busca con long double (80 bits),
   pero la decision final es exacta con enteros grandes:
   - un candidato decimal c*10^k "vuelve" si cae en el intervalo de
     redondeo del doble (puntos medios con sus vecinos, paridad en
     los bordes), comparado sin redondeo;
   - entre los candidatos que vuelven se elige el mas cercano al
     valor exacto m*2^e (empate -> ultimo digito par).
   Sin llamadas externas. */

typedef unsigned long long u64;

static long double pf10(int e) {
    long double r = 1.0L;
    if (e >= 0) {
        while (e >= 18) { r *= 1.0e18L; e -= 18; }
        while (e > 0)   { r *= 10.0L;   e -= 1; }
    } else {
        while (e <= -18) { r /= 1.0e18L; e += 18; }
        while (e < 0)    { r /= 10.0L;   e += 1; }
    }
    return r;
}

/* entero grande sin signo, little-endian en base 2^32 */
#define NL 80
typedef struct { unsigned int w[NL]; } Big;

static void big_u64(Big *b, u64 v) {
    int i;
    for (i = 0; i < NL; i++) b->w[i] = 0;
    b->w[0] = (unsigned int)v;
    b->w[1] = (unsigned int)(v >> 32);
}
static void big_mul(Big *b, unsigned int m) {
    unsigned long long carry = 0;
    int i;
    for (i = 0; i < NL; i++) {
        unsigned long long cur = (unsigned long long)b->w[i] * m + carry;
        b->w[i] = (unsigned int)cur;
        carry = cur >> 32;
    }
}
static void big_shl(Big *b, int bits) {
    int limbs = bits / 32;
    int rem = bits % 32;
    int i;
    if (limbs > 0) {
        for (i = NL - 1; i >= 0; i--)
            b->w[i] = (i - limbs >= 0) ? b->w[i - limbs] : 0U;
    }
    if (rem) {
        unsigned int carry = 0;
        for (i = 0; i < NL; i++) {
            unsigned int nw = (b->w[i] << rem) | carry;
            carry = b->w[i] >> (32 - rem);
            b->w[i] = nw;
        }
    }
}
static int big_cmp(const Big *a, const Big *b) {
    int i;
    for (i = NL - 1; i >= 0; i--) {
        if (a->w[i] != b->w[i]) return a->w[i] > b->w[i] ? 1 : -1;
    }
    return 0;
}
/* a -= b (requiere a >= b) */
static void big_sub(Big *a, const Big *b) {
    unsigned long long borrow = 0;
    int i;
    for (i = 0; i < NL; i++) {
        unsigned long long ai = a->w[i];
        unsigned long long bi = (unsigned long long)b->w[i] + borrow;
        if (ai >= bi) { a->w[i] = (unsigned int)(ai - bi); borrow = 0; }
        else { a->w[i] = (unsigned int)((1ULL << 32) + ai - bi); borrow = 1; }
    }
}

/* Construye N * 2^t para cand*10^k (k puede ser negativo: el 5^-k
   se multiplica del lado del mantisa, ver build_mant). */
static void build_cand(Big *b, u64 cand, int k, int *t) {
    big_u64(b, cand);
    if (k >= 0) {
        int i;
        for (i = 0; i < k; i++) big_mul(b, 5U);
        *t = k;
    } else {
        *t = k;
    }
}
static void build_mant(Big *b, u64 m, int e, int k, int *t) {
    big_u64(b, m);
    if (k < 0) {
        int i;
        for (i = 0; i < -k; i++) big_mul(b, 5U);
    }
    *t = e;
}
/* compara cand*10^k con m*2^e: -1/0/1 */
static int cmp_cand_mant(u64 cand, int k, u64 m, int e) {
    Big a, b;
    int ta, tb;
    build_cand(&a, cand, k, &ta);
    build_mant(&b, m, e, k, &tb);
    if (ta > tb) big_shl(&a, ta - tb);
    else if (tb > ta) big_shl(&b, tb - ta);
    return big_cmp(&a, &b);
}
/* |cand*10^k - m*2^e| en out (escalado comun, solo para comparar) */
static void dist_cand_mant(u64 cand, int k, u64 m, int e, Big *out) {
    Big a, b;
    int ta, tb;
    build_cand(&a, cand, k, &ta);
    build_mant(&b, m, e, k, &tb);
    if (ta > tb) big_shl(&a, ta - tb);
    else if (tb > ta) big_shl(&b, tb - ta);
    if (big_cmp(&a, &b) >= 0) { *out = a; big_sub(out, &b); }
    else { *out = b; big_sub(out, &a); }
}
/* ¿el decimal cand*10^(E-(p-1)) redondea (ties-to-even) a m*2^e? */
static int cand_roundtrips(u64 cand, int E, int p, u64 m, int e, int expf) {
    int k = E - (p - 1);
    int even = (m & 1ULL) == 0;
    int c;
    /* punto medio superior: (2m+1) * 2^(e-1) */
    c = cmp_cand_mant(cand, k, 2ULL * m + 1ULL, e - 1);
    if (c > 0) return 0;
    if (c == 0 && !even) return 0;
    /* punto medio inferior */
    if (expf > 1 && m == (1ULL << 52)) {
        /* x es potencia de dos: el hueco inferior es la mitad */
        c = cmp_cand_mant(cand, k, 4ULL * m - 1ULL, e - 2);
    } else {
        c = cmp_cand_mant(cand, k, 2ULL * m - 1ULL, e - 1);
    }
    if (c < 0) return 0;
    if (c == 0 && !even) return 0;
    return 1;
}

unsigned long fmt_real(u64 bits, char *out) {
    unsigned long n = 0;
    int neg = (bits >> 63) != 0;
    int exp = (int)((bits >> 52) & 0x7FFULL);
    u64 frac = bits & ((1ULL << 52) - 1ULL);
    if (exp == 0x7FF) {
        if (frac) { out[n++] = 'n'; out[n++] = 'a'; out[n++] = 'n'; }
        else {
            if (neg) out[n++] = '-';
            out[n++] = 'i'; out[n++] = 'n'; out[n++] = 'f';
        }
        return n;
    }
    if (exp == 0 && frac == 0) {
        if (neg) out[n++] = '-';
        out[n++] = '0'; out[n++] = '.'; out[n++] = '0';
        return n;
    }
    u64 m;
    int e;
    if (exp == 0) { m = frac; e = -1074; }
    else { m = (1ULL << 52) | frac; e = exp - 1023 - 52; }

    union { u64 u; double d; } cvt;
    cvt.u = bits;
    long double x = (long double)cvt.d;
    if (x < 0) x = -x;
    int E = (int)(((long double)(exp - 1023)) * 0.30102999566398119521376L);
    long double a = x * pf10(-E);
    while (a >= 10.0L) { a /= 10.0L; E++; }
    while (a < 1.0L)   { a *= 10.0L; E--; }

    char digs[20];
    int ndig = 0;
    {
        int p;
        for (p = 1; p <= 17 && ndig == 0; p++) {
            long double sc = a * pf10(p - 1);
            u64 lim = 1;
            int i;
            for (i = 0; i < p; i++) lim *= 10ULL;
            long long n0ll = (long long)(u64)sc;
            /* candidatos: n0-2 .. n0+3, mas el renormalizado */
            u64 cand[8];
            int ec[8];
            int nc = 0;
            int d;
            for (d = -2; d <= 3; d++) {
                long long c = n0ll + d;
                if (c < (long long)(lim / 10ULL) || c >= (long long)lim) continue;
                cand[nc] = (u64)c; ec[nc] = E; nc++;
            }
            cand[nc] = lim / 10ULL; ec[nc] = E + 1; nc++;
            int best = -1;
            Big bestdist;
            for (i = 0; i < nc; i++) {
                if (!cand_roundtrips(cand[i], ec[i], p, m, e, exp)) continue;
                Big dist;
                dist_cand_mant(cand[i], ec[i] - (p - 1), m, e, &dist);
                if (best < 0) { best = i; bestdist = dist; continue; }
                if (ec[i] != ec[best]) continue;
                int dc = big_cmp(&dist, &bestdist);
                if (dc < 0 ||
                    (dc == 0 && (cand[i] % 2ULL) == 0ULL && (cand[best] % 2ULL) == 1ULL)) {
                    best = i; bestdist = dist;
                }
            }
            if (best >= 0) {
                char tmp[20];
                int tn = 0;
                u64 v = cand[best];
                do { tmp[tn++] = (char)('0' + (v % 10ULL)); v /= 10ULL; } while (v);
                while (tn < p) tmp[tn++] = '0';
                ndig = p;
                for (i = 0; i < ndig; i++) digs[i] = tmp[ndig - 1 - i];
                E = ec[best];
            }
        }
        if (ndig == 0) {
            /* respaldo (inalcanzable): 17 digitos, el mas cercano */
            int p = 17;
            long double sc = a * pf10(p - 1);
            u64 lim = 1;
            int i;
            for (i = 0; i < p; i++) lim *= 10ULL;
            u64 nn = (u64)sc;
            int e2 = E;
            if (nn >= lim) { nn = lim / 10ULL; e2 = E + 1; }
            else if (sc - (long double)nn >= 0.5L && nn + 1 < lim) nn++;
            char tmp[20];
            int tn = 0;
            u64 v = nn;
            do { tmp[tn++] = (char)('0' + (v % 10ULL)); v /= 10ULL; } while (v);
            while (tn < 17) tmp[tn++] = '0';
            ndig = 17;
            for (i = 0; i < ndig && i < tn; i++) digs[i] = tmp[tn - 1 - i];
            E = e2;
        }
    }
    while (ndig > 1 && digs[ndig - 1] == '0') ndig--;

    if (neg) out[n++] = '-';
    if (E < -4 || E >= 16) {
        int i;
        out[n++] = digs[0];
        if (ndig > 1) {
            out[n++] = '.';
            for (i = 1; i < ndig; i++) out[n++] = digs[i];
        }
        out[n++] = 'e';
        int ae = E;
        if (ae < 0) { out[n++] = '-'; ae = -ae; } else { out[n++] = '+'; }
        if (ae >= 100) {
            out[n++] = (char)('0' + ae / 100);
            ae %= 100;
            out[n++] = (char)('0' + ae / 10);
            out[n++] = (char)('0' + ae % 10);
        } else if (ae >= 10) {
            out[n++] = (char)('0' + ae / 10);
            out[n++] = (char)('0' + ae % 10);
        } else {
            out[n++] = '0';
            out[n++] = (char)('0' + ae);
        }
        return n;
    }
    {
        int decpt = E + 1;
        int i;
        if (decpt <= 0) {
            out[n++] = '0'; out[n++] = '.';
            for (i = 0; i < -decpt; i++) out[n++] = '0';
            for (i = 0; i < ndig; i++) out[n++] = digs[i];
        } else if (decpt >= ndig) {
            for (i = 0; i < ndig; i++) out[n++] = digs[i];
            for (i = ndig; i < decpt; i++) out[n++] = '0';
            out[n++] = '.'; out[n++] = '0';
        } else {
            for (i = 0; i < decpt; i++) out[n++] = digs[i];
            out[n++] = '.';
            for (i = decpt; i < ndig; i++) out[n++] = digs[i];
        }
        return n;
    }
}
