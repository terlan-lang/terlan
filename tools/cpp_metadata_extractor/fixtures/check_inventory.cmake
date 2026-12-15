execute_process(
  COMMAND "${EXTRACTOR}" --inventory --header-root "${FIXTURES}"
          --header "${FIXTURES}/inventory.cpp" --namespace api_fixture
          --output "${OUT}" "${FIXTURES}/inventory.cpp" -- -std=c++17
  COMMAND_ERROR_IS_FATAL ANY)
file(READ "${OUT}" inventory)
string(JSON count LENGTH "${inventory}" declarations)
if(NOT count EQUAL 7 OR inventory MATCHES "secret|Hidden|local|Excluded")
  message(FATAL_ERROR "Unexpected public API inventory: ${inventory}")
endif()
foreach(index RANGE 0 6)
  string(JSON usr GET "${inventory}" declarations ${index} id)
  string(JSON kind GET "${inventory}" declarations ${index} kind)
  list(APPEND ids "${usr}")
  list(APPEND kinds "${kind}")
endforeach()
list(REMOVE_DUPLICATES ids)
list(LENGTH ids distinct_count)
list(SORT kinds)
if(NOT distinct_count EQUAL 7 OR NOT kinds STREQUAL "alias;alias;constructor;function;method;method;record")
  message(FATAL_ERROR "Missing declarations or collapsed overloads: ${inventory}")
endif()
