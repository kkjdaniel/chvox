cmake_minimum_required(VERSION 3.24)
project(chvox-engine NONE)
include(ExternalProject)

set(COMMIT f59704f82f28f59137979d20691f28f331485584)
set(SHA256 9c21e9bbc52b17576e22d3c0149a9c4be0cef10ddd8937b9b4ae57a5cd0e0e72)

set(OPTIONS
    -DCMAKE_BUILD_TYPE=Release
    -DCMAKE_RUNTIME_OUTPUT_DIRECTORY_RELEASE=<BINARY_DIR>/out
    -DCMAKE_LIBRARY_OUTPUT_DIRECTORY_RELEASE=<BINARY_DIR>/out
    -DAUDIOCPP_MODEL_SET=custom
    -DAUDIOCPP_MODELS=voxtream3
    -DAUDIOCPP_DEPLOYMENT_BUILD=ON
    -DAUDIOCPP_STATIC_ESPEAK=ON
    -DAUDIOCPP_BUILD_C_API=ON
    -DAUDIOCPP_BUILD_NATIVE_MODEL_MANAGER=OFF
    -DENGINE_ENABLE_NATIVE_CPU=OFF
    -DENGINE_ENABLE_OPENMP=OFF
    -DGGML_OPENMP=OFF)

if(CMAKE_HOST_SYSTEM_NAME STREQUAL "Darwin")
    set(LIBRARY libaudiocpp.dylib)
    list(APPEND OPTIONS
        -DENGINE_ENABLE_METAL=ON
        -DENGINE_ENABLE_ANE=OFF
        -DCMAKE_OSX_DEPLOYMENT_TARGET=13.3)
else()
    list(APPEND OPTIONS -DENGINE_ENABLE_VULKAN=ON)
    if(CMAKE_HOST_SYSTEM_NAME STREQUAL "Windows")
        set(LIBRARY audiocpp.dll)
        list(APPEND OPTIONS
            -DCMAKE_POLICY_DEFAULT_CMP0091=NEW
            -DCMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded)
    else()
        set(LIBRARY libaudiocpp.so)
        list(APPEND OPTIONS -DCMAKE_SHARED_LINKER_FLAGS=-s)
    endif()
    if(VULKAN)
        list(APPEND OPTIONS -DCMAKE_PREFIX_PATH=${VULKAN})
    endif()
endif()

find_program(GIT git REQUIRED)
ExternalProject_Add(audiocpp
    URL https://github.com/0xShug0/audio.cpp/archive/${COMMIT}.tar.gz
    URL_HASH SHA256=${SHA256}
    DOWNLOAD_NAME audiocpp.tar.gz
    DOWNLOAD_DIR ${CMAKE_BINARY_DIR}/download
    SOURCE_DIR ${CMAKE_BINARY_DIR}/src
    BINARY_DIR ${CMAKE_BINARY_DIR}/build
    # The ceiling hides Chvox's own repository: inside one, git would skip these files without a word.
    PATCH_COMMAND ${CMAKE_COMMAND} -E env GIT_CEILING_DIRECTORIES=${CMAKE_BINARY_DIR}
        ${GIT} apply ${CMAKE_SOURCE_DIR}/chvox.patch
        COMMAND ${CMAKE_COMMAND} -E copy ${CMAKE_SOURCE_DIR}/storyteller.h <SOURCE_DIR>/include/engine/chvox/storyteller.h
        COMMAND ${CMAKE_COMMAND} -E copy ${CMAKE_SOURCE_DIR}/storyteller.cpp <SOURCE_DIR>/src/chvox/storyteller.cpp
    CMAKE_ARGS ${OPTIONS}
    BUILD_COMMAND ${CMAKE_COMMAND} --build <BINARY_DIR> --target audiocpp --parallel
    INSTALL_COMMAND ${CMAKE_COMMAND} -E copy
        <BINARY_DIR>/out/${LIBRARY} ${CMAKE_SOURCE_DIR}/../files/${LIBRARY}
    USES_TERMINAL_BUILD ON)
