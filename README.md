# LukiInstaller

Instalador gráfico de paquetes para Linux, desarrollado con Tauri 2, Solid y Rust. Abre un archivo desde la aplicación, arrástralo a la ventana o elige **Abrir con LukiInstaller** en el gestor de archivos después de instalar el paquete DEB de LukiInstaller.

![LukiInstaller el mejor de su categoria](./assets/image.png)

## Formatos

| Formato | Operación | Requisitos |
| --- | --- | --- |
| DEB | Instala con APT y solicita autorización mediante PolicyKit | `apt-get`, `pkexec` |
| RPM | Instala con DNF, Zypper o RPM, según disponibilidad | `pkexec` y uno de esos gestores |
| Flatpak / Flatpak Ref | Instala para el usuario actual | `flatpak` |
| AppImage | Copia a `~/.local/opt/lukiinstaller` y crea un lanzador en el menú | Permiso de escritura en el directorio personal |
| BIN, x86_64, aarch64 y ELF sin extensión | Instala como aplicación portátil y crea un lanzador | Arquitectura compatible |
| SH / RUN | Ejecuta el script con el usuario actual tras confirmación | `sh` |

Para elegir archivos desde la ventana se necesita Zenity o KDialog. También se puede abrir un archivo desde la línea de comandos con `lukiinstaller /ruta/al/archivo.deb`.

Los paquetes DEB y RPM utilizan los lanzadores incluidos por sus propios paquetes. Las aplicaciones AppImage conservan el icono, el nombre, el comentario, las categorías y las asociaciones de archivos de su archivo `.desktop` interno; los ejecutables portátiles sin esos metadatos reciben un icono genérico. Los scripts se ejecutan con los permisos del usuario y pueden modificar sus archivos. Los instaladores RUN binarios sin permiso de ejecución se ejecutan desde una copia temporal.

## Desarrollo

Se necesitan Node.js, npm, Rust y las dependencias nativas de Tauri para Linux. En Linux Mint / Ubuntu se pueden instalar las bibliotecas de desarrollo de WebKitGTK 4.1, GTK 3 y las herramientas de compilación según la [guía de Tauri](https://v2.tauri.app/start/prerequisites/).

```bash
npm ci
npm run dev                 # Solo interfaz web
npm run tauri dev           # Aplicación de escritorio
npm run check               # Tipos TypeScript y compilación web
cargo test --manifest-path src-tauri/Cargo.toml
npm run tauri build         # Paquetes DEB y AppImage
```

Los paquetes se generan en `src-tauri/target/release/bundle`. El DEB registra el archivo de escritorio, el icono y las asociaciones MIME. El menú «Abrir con» depende de las asociaciones MIME reconocidas por el gestor de archivos. La instalación del AppImage de LukiInstaller por sí sola no registra una asociación global.

## Estructura

- `src/App.tsx` y `src/App.css` contienen la interfaz compacta, las pestañas y la salida en streaming.
- `src-tauri/src/installer.rs` identifica los formatos, extrae metadatos e iconos reales, consulta el contenido y realiza las operaciones.
- `src-tauri/src/lib.rs` expone los comandos de Tauri, reenvía la salida de la instalación en tiempo real mediante el evento `install-output` y evita instalaciones simultáneas.
- `packaging/lukiinstaller.desktop.hbs` define el archivo de escritorio para el paquete DEB.

Las operaciones reales pueden instalar software en el sistema. Las pruebas unitarias no instalan paquetes ni solicitan privilegios.


