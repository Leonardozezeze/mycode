cmake_minimum_required(VERSION 3.19)
project(TelemetryWave VERSION 0.3.0 LANGUAGES C CXX)
set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
find_package(Qt6 6.5 REQUIRED COMPONENTS Core Widgets PrintSupport SerialPort SerialBus Concurrent)
qt_standard_project_setup()

set(CANOPENNODE_SOURCE_DIR "${CMAKE_CURRENT_SOURCE_DIR}/third_party/CANopenNode")
add_library(canopennode STATIC
    "${CANOPENNODE_SOURCE_DIR}/301/CO_Emergency.c"
    "${CANOPENNODE_SOURCE_DIR}/301/CO_HBconsumer.c"
    "${CANOPENNODE_SOURCE_DIR}/301/CO_ODinterface.c"
    "${CANOPENNODE_SOURCE_DIR}/301/CO_SDOclient.c"
    "${CANOPENNODE_SOURCE_DIR}/301/CO_fifo.c")
set_target_properties(canopennode PROPERTIES AUTOMOC OFF AUTOUIC OFF)
target_compile_features(canopennode PRIVATE c_std_99)
target_include_directories(canopennode PUBLIC
    "${CMAKE_CURRENT_SOURCE_DIR}/canopen" "${CANOPENNODE_SOURCE_DIR}")

add_library(serial_wave_backend STATIC
    protocolparser.h protocolparser.cpp machinestatus.h telemetry.h
    samplearchive.h samplearchive.cpp sessionio.h sessionio.cpp
    sessionevents.h sessionevents.cpp sessioncleanup.h sessioncleanup.cpp
    project/signaltypes.h project/signaltypes.cpp
    project/projectconfig.h project/projectconfig.cpp
    project/projectcontext.h project/projectcontext.cpp)
target_include_directories(serial_wave_backend PUBLIC ${CMAKE_CURRENT_SOURCE_DIR})
target_link_libraries(serial_wave_backend PUBLIC Qt::Core)

add_library(serial_wave_ui STATIC
    mainwindow.h mainwindow.cpp
    configstatuspanel.h configstatuspanel.cpp
    wavepanel.h wavepanel.cpp wavepanel_analysis.cpp theme.h apptheme.h
    qcustomplot.h qcustomplot.cpp
    serialpanel.h serialpanel.cpp
    canpanel.h canpanel.cpp canframe.h
    canopen/canopenclient.h canopen/canopenclient.cpp canopen/canopenpdo.cpp
    canopen/canopenpdoeditor.cpp
    canopen/canopenobjectdictionary.h canopen/canopenobjectdictionary.cpp
    canopen/canopensdopanel.h canopen/canopensdopanel.cpp
    canopen/canopenrpdopanel.h canopen/canopenrpdopanel.cpp
    canopen/canopenpdoeditorpanel.h canopen/canopenpdoeditorpanel.cpp
    canopen/canopentpdotypes.h canopen/canopentpdotypes.cpp
    canopen/canopenwavebinding.h canopen/canopenwavebinding.cpp
    canopen/canopencommanddeck.h canopen/canopencommanddeck.cpp
    canopen/canopenconsole.h canopen/canopenconsole.cpp
    logpanel.h logpanel.cpp
    uartterminal.h uartterminal.cpp
    shellcommanddialog.h shellcommanddialog.cpp
    commandbar.h commandbar.cpp
    statuspanel.h statuspanel.cpp
    recordingpanel.h recordingpanel.cpp)
target_link_libraries(serial_wave_ui PUBLIC serial_wave_backend Qt::Widgets Qt::PrintSupport Qt::SerialPort Qt::SerialBus Qt::Concurrent)
target_link_libraries(serial_wave_ui PRIVATE canopennode)
qt_add_executable(TelemetryWave WIN32 MACOSX_BUNDLE main.cpp)
target_link_libraries(TelemetryWave PRIVATE serial_wave_ui)
target_compile_definitions(TelemetryWave PRIVATE TELEMETRY_WAVE_VERSION="${PROJECT_VERSION}")
set_target_properties(TelemetryWave PROPERTIES
    MACOSX_BUNDLE_SHORT_VERSION_STRING "${PROJECT_VERSION}"
    MACOSX_BUNDLE_BUNDLE_VERSION "${PROJECT_VERSION}")

if(APPLE)
    # Qt's peakcan plugin loads the bare name "PCBUSB" via dlopen().
    # MacCAN installs libPCBUSB.dylib, which that lookup does not find.
    find_library(PCBUSB_LIBRARY NAMES PCBUSB PATHS /usr/local/lib /opt/homebrew/lib)
    if(PCBUSB_LIBRARY)
        add_custom_command(TARGET TelemetryWave POST_BUILD
            COMMAND ${CMAKE_COMMAND} -E make_directory
                "$<TARGET_BUNDLE_DIR:TelemetryWave>/Contents/Frameworks"
            COMMAND ${CMAKE_COMMAND} -E copy_if_different "${PCBUSB_LIBRARY}"
                "$<TARGET_BUNDLE_DIR:TelemetryWave>/Contents/Frameworks/PCBUSB"
            VERBATIM)
    else()
        message(STATUS "MacCAN libPCBUSB not found; install it and reconfigure to enable PCAN on macOS")
    endif()
endif()

include(CTest)
if(BUILD_TESTING)
    find_package(Qt6 REQUIRED COMPONENTS Test)
    qt_add_executable(serial_wave_tests tests/test_serial_wave.cpp)
    target_link_libraries(serial_wave_tests PRIVATE serial_wave_ui Qt::Test)
    add_test(NAME serial_wave_tests COMMAND serial_wave_tests)
    set_tests_properties(serial_wave_tests PROPERTIES ENVIRONMENT "QT_QPA_PLATFORM=offscreen")

    # 工程配置模型是纯 Qt::Core，单独成目标，改配置层时不必重编整个界面。
    qt_add_executable(project_config_tests tests/test_projectconfig.cpp)
    target_link_libraries(project_config_tests PRIVATE serial_wave_backend Qt::Test)
    add_test(NAME project_config_tests COMMAND project_config_tests)
    set_tests_properties(project_config_tests PROPERTIES ENVIRONMENT "QT_QPA_PLATFORM=offscreen")

    qt_add_executable(project_context_tests tests/test_projectcontext.cpp)
    target_link_libraries(project_context_tests PRIVATE serial_wave_backend Qt::Test)
    add_test(NAME project_context_tests COMMAND project_context_tests)
    set_tests_properties(project_context_tests PROPERTIES ENVIRONMENT "QT_QPA_PLATFORM=offscreen")

    # 界面层测试：验证按钮/面板确实由工程配置生成，而不是代码里写死的。
    # EXAMPLE_DIR 让测试能直接加载仓库里那份示例工程。
    qt_add_executable(command_deck_tests tests/test_commanddeck.cpp)
    target_link_libraries(command_deck_tests PRIVATE serial_wave_ui Qt::Test)
    target_compile_definitions(command_deck_tests PRIVATE
        EXAMPLE_DIR="${CMAKE_CURRENT_SOURCE_DIR}/examples")
    add_test(NAME command_deck_tests COMMAND command_deck_tests)
    set_tests_properties(command_deck_tests PROPERTIES ENVIRONMENT "QT_QPA_PLATFORM=offscreen")
endif()

install(TARGETS TelemetryWave
    BUNDLE DESTINATION .
    RUNTIME DESTINATION ${CMAKE_INSTALL_BINDIR}
    LIBRARY DESTINATION ${CMAKE_INSTALL_LIBDIR})
if(APPLE AND PCBUSB_LIBRARY)
    install(FILES "${PCBUSB_LIBRARY}"
        DESTINATION "TelemetryWave.app/Contents/Frameworks" RENAME PCBUSB)
endif()
qt_generate_deploy_app_script(TARGET TelemetryWave OUTPUT_SCRIPT deploy_script NO_UNSUPPORTED_PLATFORM_ERROR)
install(SCRIPT ${deploy_script})
