#include "Anillo.h"
#include <stdatomic.h>
#include <stdlib.h>

enum { CAPACIDAD = 768000 };

struct AnilloPcm {
    _Atomic uint64_t escrito;
    _Atomic uint64_t leido;
    _Atomic int32_t error;
    _Atomic bool detenido;
    float datos[CAPACIDAD];
};

AnilloPcm *voz_anillo_crear(void) {
    AnilloPcm *a = calloc(1, sizeof(*a));
    if (a) {
        atomic_init(&a->escrito, 0);
        atomic_init(&a->leido, 0);
        atomic_init(&a->error, 0);
        atomic_init(&a->detenido, false);
    }
    return a;
}

void voz_anillo_liberar(AnilloPcm *a) {
    volatile float *pcm = a->datos;
    for (size_t i = 0; i < CAPACIDAD; i++) { pcm[i] = 0; }
    free(a);
}

void voz_anillo_marcar(AnilloPcm *a, int32_t error) {
    int32_t previo = 0;
    if (!atomic_load(&a->detenido)) {
        atomic_compare_exchange_strong(&a->error, &previo, error);
    }
}

void voz_anillo_detener(AnilloPcm *a) { atomic_store(&a->detenido, true); }

bool voz_anillo_activo(AnilloPcm *a) {
    return !atomic_load_explicit(&a->detenido, memory_order_relaxed)
        && atomic_load_explicit(&a->error, memory_order_relaxed) == 0;
}

int32_t voz_anillo_cantidad(AnilloPcm *a) {
    uint64_t leido = atomic_load_explicit(&a->leido, memory_order_relaxed);
    return (int32_t)(atomic_load_explicit(&a->escrito, memory_order_acquire) - leido);
}

void voz_anillo_escribir(AnilloPcm *a, float *const *pcm, int32_t cuadros,
                        int32_t canales, bool intercalado) {
    if (!voz_anillo_activo(a)) { return; }
    const uint64_t escrito = atomic_load_explicit(&a->escrito, memory_order_relaxed);
    const uint64_t leido = atomic_load_explicit(&a->leido, memory_order_acquire);
    if ((uint64_t)cuadros > CAPACIDAD - (escrito - leido)) {
        voz_anillo_marcar(a, -2);
        return;
    }
    size_t pos = escrito % CAPACIDAD;
    for (int32_t i = 0; i < cuadros; i++) {
        float total = 0;
        for (int32_t c = 0; c < canales; c++) {
            total += intercalado ? pcm[0][i * canales + c] : pcm[c][i];
        }
        a->datos[pos] = total / (float)canales;
        if (++pos == CAPACIDAD) { pos = 0; }
    }
    atomic_store_explicit(&a->escrito, escrito + (uint64_t)cuadros, memory_order_release);
}

int32_t voz_anillo_leer(AnilloPcm *a, float *salida, int32_t capacidad) {
    const uint64_t leido = atomic_load_explicit(&a->leido, memory_order_relaxed);
    const int32_t disponibles = voz_anillo_cantidad(a);
    if (!disponibles) { return atomic_load(&a->error); }
    const int32_t n = disponibles < capacidad ? disponibles : capacidad;
    size_t pos = leido % CAPACIDAD;
    for (int32_t i = 0; i < n; i++) {
        salida[i] = a->datos[pos];
        a->datos[pos] = 0;
        if (++pos == CAPACIDAD) { pos = 0; }
    }
    atomic_store_explicit(&a->leido, leido + (uint64_t)n, memory_order_release);
    return n;
}
