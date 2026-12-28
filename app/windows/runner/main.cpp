#include <flutter/dart_project.h>
#include <windows.h>

#include "flutter_window.h"

static void LaunchBundledDesktopAgent() {
  wchar_t exe_path[MAX_PATH]{};
  if (GetModuleFileNameW(nullptr, exe_path, MAX_PATH) == 0) return;
  std::wstring dir(exe_path);
  auto slash = dir.find_last_of(L"\\/");
  if (slash == std::wstring::npos) return;
  std::wstring agent = dir.substr(0, slash + 1) + L"zev-desktop-agent.exe";
  STARTUPINFOW si{};
  si.cb = sizeof(si);
  PROCESS_INFORMATION pi{};
  if (CreateProcessW(agent.c_str(), nullptr, nullptr, nullptr, FALSE, CREATE_NO_WINDOW, nullptr, nullptr, &si, &pi)) {
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
  }
}

int APIENTRY wWinMain(_In_ HINSTANCE, _In_opt_ HINSTANCE, _In_ wchar_t*, _In_ int) {
  ::CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED);
  LaunchBundledDesktopAgent();

  flutter::DartProject project(L"data");
  FlutterWindow window(project);
  if (!window.Create(L"ZevBot", 1180, 780)) {
    return EXIT_FAILURE;
  }

  MSG msg;
  while (GetMessage(&msg, nullptr, 0, 0)) {
    TranslateMessage(&msg);
    DispatchMessage(&msg);
  }
  ::CoUninitialize();
  return EXIT_SUCCESS;
}
