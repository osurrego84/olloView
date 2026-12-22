<p align="center"><img src="assets/logo.png" alt="Logo de olloView" width="128"></p>

<h1 align="center">olloView</h1>

<p align="center">Cliente de APIs de escritorio hecho en Rust (egui/eframe). Antes se llamaba Banconautas.</p>

> olloView es un proyecto independiente: no está afiliado, patrocinado ni respaldado por Postman, Inc. ni por ninguna otra empresa. «Postman» es una marca de su dueño y se menciona solo para indicar compatibilidad (importar y exportar colecciones y scripts).

**Descarga:** la versión portable para Windows 10/11 (64 bits) está en [Releases](../../releases/latest): descomprime el zip y abre `olloView.exe`.

Tema claro y oscuro con botones amarillos en forma de píldora, tarjetas limpias e íconos de línea ([Phosphor](https://phosphoricons.com), MIT).

## Funciones
- Colecciones: crear, renombrar, eliminar (clic derecho sobre la colección).
- Requests: crear, renombrar, duplicar, mover y eliminar; editar el método, la URL, los Params, la Auth, los Headers, el Body y los Tests.
- **Carpetas y subcarpetas** dentro de las colecciones (clic derecho → Nueva carpeta / Mover a carpeta…).
- **Pestañas**: varios requests abiertos a la vez (`Ctrl+W` o clic central para cerrar).
- **Tests** sobre la respuesta: status, tiempo, headers, body o campos JSON (`data.items[0].id`) con «es igual a», «contiene», «mayor/menor que», «existe»…; el resultado sale en la pestaña Tests de la respuesta.
- **Guardar en variables** datos de la respuesta (p. ej. el token del login) en el entorno, la colección o las globales.
- **Collection Runner**: ejecuta una colección o carpeta en orden, con iteraciones y espera entre requests, y muestra qué pasó y qué falló.
- **Entornos y variables**: `{{variable}}` en URL, params, headers, body y auth. Variables globales, de colección y de entorno (gana la más concreta) y dinámicas: `{{$guid}}`, `{{$timestamp}}`, `{{$isoTimestamp}}`, `{{$randomInt}}`. El entorno activo se elige arriba a la derecha (**⚙ Entornos** para editarlos).
- **Autenticación**: Bearer Token, Basic Auth y API Key (en header o query), por request o heredada de la colección.
- **Tipos de body**: none, raw (Text, JSON, XML, HTML, JavaScript; pone el Content-Type), x-www-form-urlencoded y form-data con archivos.
- **Scripts pre-request y post-response** en JavaScript (motor QuickJS integrado), con el objeto `pm` de Postman: `pm.environment`, `pm.collectionVariables`, `pm.globals`, `pm.variables`, `pm.request` (modificable antes del envío), `pm.response`, `pm.test`, `pm.expect` (estilo Chai), `pm.sendRequest`, `pm.cookies`, `pm.execution.setNextRequest`/`skipRequest`, `console.log` y la API antigua (`tests[]`, `postman.setEnvironmentVariable`…).
  - Corren en orden colección → carpetas → request (⋯ → Scripts en la colección o la carpeta; pestaña **Scripts** en el request).
  - **Snippets**: panel con fragmentos listos (tests de status, tiempos, JSON, guardar variables, firmar con HMAC, pedir un token…) que se insertan donde está el cursor.
  - **Paquetes** (botón 📦 arriba): código reutilizable que se carga con `pm.require('@olloview/nombre')`. Incluidos: `crypto-js` (MD5, SHA-1/256/384/512, HMAC, Base64…), `uuid` y `chai`.
  - La salida de `console` sale en la pestaña **Consola** de la respuesta, y los `pm.test` en la pestaña Tests.
  - Los scripts no pueden leer archivos ni ejecutar programas, y se cortan a los 30 s.
- **Bóveda de secretos** (Herramientas → Bóveda de secretos): para client-id, client-secret, tokens y claves.
  - Se guardan cifrados con **AES-256-GCM**: con clave de 256 bits mantienen 128 bits de seguridad incluso frente a un computador cuántico (algoritmo de Grover), el nivel que piden NIST y CNSA 2.0. La clave se genera al azar y queda en `datos/boveda.clave` protegida con DPAPI de Windows (solo la abre tu usuario de Windows).
  - Nunca se muestran. Cada request elige sus credenciales: en Headers, **Añadir de la bóveda** agrega una fila con el header sugerido y la etiqueta «Credencial cargada · nombre» en lugar del valor (se puede apagar con el check o quitar). También se pueden usar con `{{vault:nombre}}` en la URL, headers, body o auth. Solo se descifran en el momento de enviar.
  - Si una respuesta, un error o la consola los devuelven, se tapan con `••••••`. El código generado muestra `{{vault:nombre}}`.
  - Si un header con pinta de privado (`client-secret`, `api-key`, `Authorization`…) tiene el valor a la vista, la pestaña Headers ofrece **Mover a la bóveda**.
  - **Contraseña para exportar** (opcional, al pie de la ventana de la bóveda): permite llevar los secretos a otro equipo con «Exportar todo olloView». El archivo se cifra con AES-256-GCM y una clave derivada con Argon2id. La contraseña no se guarda ni se puede recuperar; para cambiarla o quitarla se pide la actual (salvo que la bóveda esté vacía). Al importar, los secretos se suman a los del equipo y, si coincide el nombre, queda el del archivo.
  - Al copiar la carpeta a otro equipo o usuario, los secretos no se pueden descifrar: usa Exportar todo con contraseña o vuelve a escribirlos.
- **Pruebas de rendimiento** (⚡ Rendimiento): TPS objetivo, duración, rampa, concurrencia y criterios de aceptación (p95, errores, TPS logrado), con informe en PDF.
- **Flujos automatizados** (pestaña **Flujos**, entre Colecciones e Historial): varios requests que se ejecutan en orden.
  - Cada paso es una copia propia de un request (en blanco o **desde una colección**, heredando su auth y sus variables); se pueden activar, reordenar y duplicar.
  - **Variables del flujo**: valores iniciales propios que ganan a las del entorno; un paso guarda datos de su respuesta (p. ej. `token ← JSON data.token`) y los siguientes los usan con `{{token}}`. Un flujo nunca cambia tus entornos, colecciones ni globales. La pestaña Variables muestra de dónde sale cada `{{variable}}` que usan los pasos.
  - **Paso «Navegador»**: arma un enlace con los datos de los pasos anteriores (p. ej. `https://portal.com/entrar?token={{token}}`) y, al ejecutar, muestra un botón para abrirlo en el navegador elegido (Chrome, Edge, Brave, Firefox, Opera, Vivaldi o el predeterminado). Nunca se abre solo.
  - **Carpetas**: los flujos se agrupan en carpetas en la barra lateral (campo «Carpeta» del flujo o clic derecho → Mover a carpeta).
  - **Ejecución en vista isométrica**: un bloque por paso sobre un camino en zigzag (amarillo mientras corre, verde si va bien, rojo si falla, gris si no se ejecutó); al pulsar un bloque o su chip se ve su respuesta (body, headers, tests, variables guardadas y consola). Opción «Detener si un paso falla» y espera entre pasos.
- **Doble clic para renombrar** requests, carpetas y colecciones en el árbol (Enter guarda, Esc cancela).
- **Arrastrar para mover** (clic sostenido): reordena un request, pásalo a otra carpeta o a otra colección; una línea amarilla marca dónde quedará.
- **Guardar todo** con Ctrl+S: guarda todas las pestañas con cambios y los flujos.
- **Exportar / importar todo olloView** (menú Archivo): ajustes, colecciones, entornos, globales, flujos, mocks y paquetes en un archivo (sin historial) para llevarlo a otro equipo o versión. Si la bóveda tiene contraseña para exportar, el archivo incluye también los secretos, cifrados con ella, y se pide al exportar y al importar; sin contraseña, la bóveda no se exporta. Al importar se guarda una copia de seguridad y lo que no encaje con la versión se repara y queda por defecto.
- **Headers como tabla o JSON**: en la pestaña Headers, el selector Tabla / JSON muestra los mismos headers como `{ "Nombre": "valor" }`; los cambios se aplican al escribir y una línea con `//` es un header desactivado. Si el JSON tiene un error, se indica la línea y se conservan los últimos headers válidos.
- **Comentarios `//` en los body**: en JSON (y en Text cuando el resultado es JSON) lo que va después de `//` es un comentario: se ve en verde y no se envía; las comas que quedan colgando se quitan.
- **Mocks** (Herramientas → Mocks, o **Crear mock** desde cualquier respuesta): servidores de respuestas falsas en `http://localhost:3000`.
  - Rutas con método y partes variables (`/clientes/:id`, `/api/*`) y una respuesta estándar con status, headers, body y retardo para simular errores y lentitud.
  - **Reglas**: «si el body (campo JSON), un query param, un header o la ruta es igual a / distinto de / contiene / existe… responde con este status y este body»; responde la primera que se cumpla y, si ninguna, la estándar.
  - **Registro de llamadas** con la hora, el status y qué respondió; al elegir una llamada se ven los headers y el body con que llegó.
  - **Compartir por internet** sin instalar nada, como el panel de puertos de VS Code: crea un enlace `https://….lhr.life` con el `ssh` que trae Windows (localhost.run, sin cuenta), o con `cloudflared` si está instalado. El enlace funciona mientras olloView esté abierto; no pongas datos reales en los mocks.
- **Postman**: importa colecciones v2.0/v2.1 (con sus carpetas, sus scripts de colección, carpeta y request) y entornos; exporta colecciones (clic derecho → Exportar, con las reglas de tests y los scripts) y entornos.
- **Generar código** (botón **Código**): cURL, Python (requests), JavaScript (fetch) y PowerShell.
- **Importar cURL** (formatos bash, cmd y PowerShell): `-X`, `-H`, `-d/--data*`, `--json`, `-u`, `-G`, `-I`, `-A`, `-b`, `-F`…
- **Enviar** (botón o `Ctrl+Enter`): la respuesta muestra el estado, el tiempo, el tamaño, el body y los headers.
- **Vistas del body**: **Pretty** (formateado y con colores), **Raw** (tal cual llega) y **Preview** (árbol JSON plegable o vista de texto del HTML, con un botón para abrirlo en el navegador). Los JSON/XML grandes (hasta 20 MB) también se colorean sin perder fluidez.
- **Respuestas binarias**: las imágenes (PNG, JPEG, GIF, WebP, BMP, ICO) se muestran como imagen; PDF, zip y demás se pueden guardar como archivo.
- **Formato**: Auto (según el Content-Type o el contenido), JSON, XML, HTML o Text.
- **Respuesta**: pestañas Body, Headers, Cookies, Tests y Consola; copiar o guardar la respuesta en un archivo.
- **Tema** claro u oscuro (botón arriba a la derecha).
- **Historial**: pestaña 🕘 en la barra lateral con los últimos 100 envíos, agrupados por día. Al abrir uno ves su request y su respuesta; desde ahí puedes reenviarlo o guardarlo en una colección (clic derecho). Se guarda en `datos/historial.json`, con los bodies recortados a 256 KB.
- `Ctrl+S` guarda el request.

## Versión portable
`dist/olloView/olloView.exe` es un único ejecutable que no necesita instalación ni DLLs extra.
Guarda los datos en `datos/colecciones.json`, junto al .exe, así que puedes copiar la carpeta a un USB.
Si esa carpeta no se puede escribir, usa `%APPDATA%\olloView` (o `%APPDATA%\Banconautas` si ya tenías datos ahí).

## Desarrollo
```powershell
cargo run                 # modo debug
cargo test                # tests (los de red: cargo test -- --include-ignored)
cargo build --release     # genera target/release/olloView.exe
```

La carpeta `web/` contiene el prototipo HTML/JS anterior.

## Licencia
olloView se distribuye bajo la [licencia MIT](LICENSE). Los componentes de terceros y sus licencias están en [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).
