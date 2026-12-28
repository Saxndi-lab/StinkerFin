# Builds `rife.dll`, see rife.cpp. Pass -DNCNN=<folder with ncnn's source>.
cmake_minimum_required(VERSION 3.16)
project(rife CXX C)
set(CMAKE_CXX_STANDARD 11)
set(CMAKE_POSITION_INDEPENDENT_CODE ON)
set(CMAKE_CXX_VISIBILITY_PRESET hidden)

foreach(name SHARED_LIB OPENMP INSTALL_SDK SIMPLEOCV BUILD_TOOLS BUILD_EXAMPLES BUILD_BENCHMARK BUILD_TESTS PYTHON
             C_API PLATFORM_API PIXEL PIXEL_ROTATE PIXEL_AFFINE PIXEL_DRAWING INT8 BF16 WEIGHT_QUANT BATCH RUNTIME_CPU)
  set(NCNN_${name} OFF CACHE BOOL "" FORCE)
endforeach()
set(NCNN_VULKAN ON CACHE BOOL "" FORCE)
# Looks for Vulkan when it is needed, so nothing breaks where there is none.
set(NCNN_SIMPLEVK ON CACHE BOOL "" FORCE)

# Only what the model consists of, and what ncnn itself uses for it.
set(needed Input Split Concat Interp Convolution ConvolutionDepthWise BinaryOp ReLU Deconvolution PixelShuffle Crop Eltwise Sigmoid
           Packing Padding Cast Flatten InnerProduct Clip TanH HardSigmoid HardSwish Reshape)
file(STRINGS "${NCNN}/src/CMakeLists.txt" lines REGEX "^ncnn_add_layer\\(")
foreach(line ${lines})
  string(REGEX REPLACE "ncnn_add_layer\\(([A-Za-z0-9]+).*" "\\1" layer "${line}")
  if(NOT layer IN_LIST needed)
    set(WITH_LAYER_${layer} OFF CACHE BOOL "" FORCE)
  endif()
endforeach()

add_subdirectory("${NCNN}" ncnn EXCLUDE_FROM_ALL)
add_library(rife SHARED rife.cpp)
target_link_libraries(rife PRIVATE ncnn)
set_target_properties(rife PROPERTIES PREFIX "")
if(MINGW)
  # Brings the parts of the compiler along that the library needs.
  target_link_options(rife PRIVATE -static -s)
else()
  target_link_options(rife PRIVATE -s -Wl,--exclude-libs,ALL)
endif()
