#!/bin/bash
# Motor CUDA de llama.cpp: nvcc 12.9 no admite el GCC de BuzzOS, así que se compila aquí (GCC 12) y se empaqueta. Sin red ni privilegios.
# 61 = Pascal (Tesla P4); las tarjetas posteriores usan el mismo código, recompilado por el driver al cargar
set -e; cd /root/lfs-pi5; V=1.2.0; S=$PWD/llama-src; W=$S/w; P=$(mktemp -d); rm -rf $W; mkdir -p $W/cuda $W/src
for p in cuda_nvcc cuda_cudart libcublas cuda_cccl; do f=$(ls $S/dl/$p-linux-*.xz); python3 -I - $S/dl/r.json $p $f <<'P'
import sys,json,hashlib
j,p,f=sys.argv[1:]; assert hashlib.file_digest(open(f,'rb'),'sha256').hexdigest()==json.load(open(j))[p]['linux-x86_64']['sha256'],f
P
tar -xf $f -C $W/cuda --strip-components=1 --no-same-owner --exclude='*_static*.a'; done
tar -xzf $S/dl/llama.cpp-$V.tar.gz -C $W/src --strip-components=1 --no-same-owner; chown -R 65534:65534 $W
systemd-run --quiet --wait --pipe --collect -p User=65534 -p Group=65534 -p PrivateNetwork=yes -p ProtectSystem=strict -p ProtectHome=tmpfs -p BindPaths=$W:/opt/w -p ReadWritePaths=/opt/w -p NoNewPrivileges=yes -p PrivateTmp=yes -p PrivateDevices=yes -p CapabilityBoundingSet= -p MemoryMax=12G \
  -E HOME=/opt/w -E LC_ALL=C.UTF-8 -p WorkingDirectory=/opt/w /bin/bash -c "cmake -S src -B b -DCMAKE_BUILD_TYPE=Release -DGGML_NATIVE=OFF -DGGML_BACKEND_DL=ON -DGGML_CPU=ON -DGGML_CUDA=ON -DCMAKE_CUDA_COMPILER=/opt/w/cuda/bin/nvcc -DCUDAToolkit_ROOT=/opt/w/cuda -DCMAKE_CUDA_ARCHITECTURES=61 -DLLAMA_BUILD_TESTS=OFF -DLLAMA_BUILD_EXAMPLES=OFF -DCMAKE_BUILD_WITH_INSTALL_RPATH=ON -DCMAKE_INSTALL_RPATH=/usr/lib/llama.cpp -DGGML_CUDA_FA=ON && cmake --build b --target ggml-cuda -j10" > logs/llama-cuda.log 2>&1 || { tail -25 logs/llama-cuda.log; exit 1; }
D=$P/usr/lib/llama.cpp; mkdir -p $D; cp -L $(find $W/b -name 'libggml-cuda.so' | head -1) $D/; strip --strip-unneeded $D/libggml-cuda.so
# bibliotecas de NVIDIA que su licencia deja distribuir con un programa, sin tocar
for l in libcudart.so.12 libcublas.so.12 libcublasLt.so.12; do cp -L $W/cuda/lib/$l $D/; done
install -Dm644 $W/src/LICENSE $P/usr/share/licenses/llama-cpp-cuda/LICENSE; install -m644 $W/cuda/LICENSE $P/usr/share/licenses/llama-cpp-cuda/LICENSE.NVIDIA; chown -R root:root $P
buzzos/target/x86_64-unknown-linux-musl/release/bpm pack $P --name llama-cpp-cuda --version $V-1 --description "llama.cpp en tarjetas NVIDIA (CUDA 12.9)" --depends llama-cpp --depends nvidia-cuda -o ${OUT:-/mnt/lfs-pi5/var/lib/bpm/repo/next}
du -sh $P; rm -rf $P; echo LLAMA_CUDA_OK
