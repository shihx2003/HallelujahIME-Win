cmake_minimum_required(VERSION 3.24)

# Must be set before project() for MSVC static CRT (/MT).
set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")

project(HallelujahTsf LANGUAGES CXX)

if(CMAKE_SIZEOF_VOID_P EQUAL 8)
    set(HALLELUJAH_TSF_OUTPUT_NAME "HallelujahTsf64")
elseif(CMAKE_SIZEOF_VOID_P EQUAL 4)
    set(HALLELUJAH_TSF_OUTPUT_NAME "HallelujahTsf32")
else()
    message(FATAL_ERROR "Unsupported pointer size: ${CMAKE_SIZEOF_VOID_P}")
endif()

add_library(HallelujahTsf SHARED
    src/candidate_click.cpp
    src/class_factory.cpp
    src/dllmain.cpp
    src/edit_session.cpp
    src/key_event_sink.cpp
    src/registration.cpp
    src/text_service.cpp
    src/exports.def
    "${CMAKE_CURRENT_SOURCE_DIR}/../protocol/cpp/protocol.cpp"
    "${CMAKE_CURRENT_SOURCE_DIR}/../protocol/cpp/pipe_client.cpp"
)

set_target_properties(HallelujahTsf PROPERTIES
    OUTPUT_NAME "${HALLELUJAH_TSF_OUTPUT_NAME}"
    CXX_STANDARD 20
    CXX_STANDARD_REQUIRED ON
    CXX_EXTENSIONS OFF
)

if(MSVC)
    target_compile_options(HallelujahTsf PRIVATE
        /W4
        /utf-8
        /permissive-
        /EHsc
    )
    target_compile_definitions(HallelujahTsf PRIVATE
        WIN32_LEAN_AND_MEAN
        NOMINMAX
        UNICODE
        _UNICODE
        WINVER=0x0A00
        _WIN32_WINNT=0x0A00
    )
endif()

target_include_directories(HallelujahTsf PRIVATE
    "${CMAKE_CURRENT_SOURCE_DIR}/src"
    "${CMAKE_CURRENT_SOURCE_DIR}/../protocol/cpp"
)

target_link_libraries(HallelujahTsf PRIVATE
    ole32
    oleaut32
    advapi32
    user32
    shell32
    uuid
)

# Exercise the same edit and key paths without loading/registering the DLL.
add_executable(TsfRegression EXCLUDE_FROM_ALL
    ../../tests/tsf_regression.cpp
    src/candidate_click.cpp
    src/edit_session.cpp
    src/key_event_sink.cpp
    src/text_service.cpp
    ../protocol/cpp/protocol.cpp
    ../protocol/cpp/pipe_client.cpp
)
set_target_properties(TsfRegression PROPERTIES
    CXX_STANDARD 20 CXX_STANDARD_REQUIRED ON CXX_EXTENSIONS OFF)
target_include_directories(TsfRegression PRIVATE src ../protocol/cpp)
target_compile_definitions(TsfRegression PRIVATE HALLELUJAH_TSF_TEST
    $<TARGET_PROPERTY:HallelujahTsf,COMPILE_DEFINITIONS>)
target_compile_options(TsfRegression PRIVATE $<TARGET_PROPERTY:HallelujahTsf,COMPILE_OPTIONS>)
target_link_libraries(TsfRegression PRIVATE ole32 oleaut32 advapi32 user32 uuid)
