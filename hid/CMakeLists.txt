cmake_minimum_required(VERSION 4.0)
project(hid-writer)

add_subdirectory(hid-rp)

set(CMAKE_CXX_STANDARD 23)

add_executable(hid-writer main.cpp)
target_link_libraries(hid-writer hid-rp)