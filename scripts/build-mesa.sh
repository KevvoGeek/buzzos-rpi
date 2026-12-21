#!/bin/bash
# Compila el paquete mesa en una raíz aparte (copia de la imagen) con clang, SPIRV-Tools y SPIRV-LLVM-Translator, que crocus e iris
# necesitan al compilar y que no forman parte de BuzzOS. Orden: mesa-deps.sh (clang…, ~50 min) y mesa-2.sh (mesa, ~10 min).
# Las rutas S=… apuntan al directorio de trabajo: cámbialo si ya no existe. Fuentes: KhronosGroup SPIRV-Headers y SPIRV-Tools
# vulkan-sdk-1.4.370.0, SPIRV-LLVM-Translator v23.1.4 y blfs/sources (llvm-project, mesa).
D=$(dirname "$0")/mesa; bash $D/mesa-deps.sh && bash $D/mesa-2.sh
