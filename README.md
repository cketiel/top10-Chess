# top10-Chess: widget de escritorio con el Top 10 mundial de ajedrez

Widget de escritorio para **Windows** que muestra siempre actualizado el **Top 10 mundial de ajedrez** en las tres modalidades: **Standard (clásico), Rapid y Blitz**, con los ratings en vivo de [2700chess](https://2700chess.com) y la [FIDE](https://ratings.fide.com) como respaldo.

Es una aplicación nativa y ligera, hecha en **Rust** con la API de Windows (Win32, Direct2D y DirectWrite): un solo `.exe` de unos 460 KB que usa unos 12 MB de RAM, sin instalador ni dependencias.

<p align="center"><img src="assets/screenshot.png" alt="Widget top10-Chess con el Top 10 mundial de ajedrez"></p>

## Un widget, no una ventana más

- **Vive en el escritorio.** Se queda pegado al fondo de pantalla, como un gadget: las ventanas abiertas quedan por encima, y las carpetas e iconos del escritorio se ven siempre sobre él. No ocupa sitio en la barra de tareas.
- **Visible con Win+D.** Al pulsar «Mostrar escritorio», el widget sigue ahí.
- **Siempre al día.** Descarga el ranking automáticamente cada 12 horas, así que siempre tienes el Top 10 actual sin hacer nada. También se puede actualizar a mano.
- **Funciona sin conexión.** Si no hay internet, muestra la última clasificación guardada.

## Qué muestra

- **Columnas:** puesto, jugador (foto redonda, nombre y bandera de su federación) y sus tres ratings.
- **Modalidad:** clic en «Rating», «Rapid» o «Blitz» para cambiar el ranking. Al abrirse muestra siempre Standard.
- **Fuentes con respaldo automático:** si 2700chess no responde, usa la lista oficial de la FIDE.

## Descarga

**[⬇ Descargar top10-Chess.exe](https://github.com/cketiel/top10-Chess/releases/latest/download/top10-Chess.exe)** (Windows 10/11, x64)

Es un único ejecutable portable: no necesita instalación. Descárgalo y ábrelo. Las versiones anteriores y sus notas están en [Releases](https://github.com/cketiel/top10-Chess/releases).

Como el ejecutable no está firmado, Windows SmartScreen puede avisar la primera vez: pulsa «Más información» → «Ejecutar de todas formas».

## Uso

- **Arrastrar:** mueve el widget; la posición se recuerda.
- **⟳ / ✕:** actualiza o cierra.
- **Logo de la FIDE del título:** abre el ranking completo en ratings.fide.com.
- **Icono de GitHub:** abre este repositorio.
- **Clic derecho:** actualizar ahora, iniciar con Windows y salir.
- **Instancia única:** abrirlo dos veces no duplica el widget.

Los datos, las banderas y las fotos se guardan en `%LOCALAPPDATA%\ChessTop10\`.

## Compilar

Requiere [Rust](https://rustup.rs/) en Windows 10/11.

```powershell
cargo build --release
```

El ejecutable queda en `target\release\chess-top10.exe`.

Pruebas con las fuentes reales (hacen peticiones a internet):

```powershell
cargo test --release -- --ignored --nocapture
```

## Créditos

- Datos: [2700chess](https://2700chess.com) y [FIDE](https://ratings.fide.com).
- Banderas: [flagcdn.com](https://flagcdn.com).
- Proyecto no oficial, sin relación con 2700chess ni con la FIDE.

## Licencia

[MIT](LICENSE)
