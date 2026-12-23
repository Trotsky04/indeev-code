#include <stdbool.h>
#include <stdint.h>

#pragma clang assume_nonnull begin

typedef struct AnilloPcm AnilloPcm;

AnilloPcm * _Nullable voz_anillo_crear(void);
void voz_anillo_liberar(AnilloPcm *a);
void voz_anillo_marcar(AnilloPcm *a, int32_t error);
void voz_anillo_detener(AnilloPcm *a);
bool voz_anillo_activo(AnilloPcm *a);
int32_t voz_anillo_cantidad(AnilloPcm *a);
void voz_anillo_escribir(AnilloPcm *a, float * _Nonnull const * _Nonnull pcm, int32_t cuadros,
                        int32_t canales, bool intercalado);
int32_t voz_anillo_leer(AnilloPcm *a, float *salida, int32_t capacidad);

#pragma clang assume_nonnull end
