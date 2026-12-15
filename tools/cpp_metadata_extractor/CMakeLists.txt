cmake_minimum_required(VERSION 3.20)
project(terlan_cpp_metadata_extractor LANGUAGES C CXX)

find_package(LLVM REQUIRED CONFIG)
find_package(Clang REQUIRED CONFIG)

add_executable(terlan-cpp-metadata-extractor src/main.cpp)
target_compile_features(terlan-cpp-metadata-extractor PRIVATE cxx_std_17)
target_include_directories(
  terlan-cpp-metadata-extractor
  SYSTEM PRIVATE
  ${LLVM_INCLUDE_DIRS}
  ${CLANG_INCLUDE_DIRS}
)
add_definitions(${LLVM_DEFINITIONS})
target_link_libraries(
  terlan-cpp-metadata-extractor
  PRIVATE
  clangAST
  clangASTMatchers
  clangBasic
  clangFrontend
  clangIndex
  clangLex
  clangTooling
  LLVMSupport
)

if(MSVC)
  target_compile_options(terlan-cpp-metadata-extractor PRIVATE /W4 /WX)
else()
  target_compile_options(
    terlan-cpp-metadata-extractor
    PRIVATE
    -Wall
    -Wextra
    -Werror
  )
endif()

include(CTest)
if(BUILD_TESTING)
  add_test(NAME cpp_public_inventory
    COMMAND ${CMAKE_COMMAND}
      -DEXTRACTOR=$<TARGET_FILE:terlan-cpp-metadata-extractor>
      -DFIXTURES=${CMAKE_CURRENT_SOURCE_DIR}/fixtures
      -DOUT=${CMAKE_CURRENT_BINARY_DIR}/public-inventory.json
      -P ${CMAKE_CURRENT_SOURCE_DIR}/fixtures/check_inventory.cmake)
endif()
