#include "flutter_window.h"

#include <flutter/generated_plugin_registrant.h>
#include <dwmapi.h>

namespace {
constexpr UINT kTrayCallbackMsg = WM_APP + 101;
constexpr wchar_t kWindowClass[] = L"ZEVBOT_NATIVE_DESKTOP_WINDOW";
constexpr wchar_t kRegKey[] = L"Software\\ZevBot\\Desktop";
}  // namespace

FlutterWindow::FlutterWindow(const flutter::DartProject& project) : project_(project) {}

FlutterWindow::~FlutterWindow() {
  Destroy();
}

bool FlutterWindow::Create(const std::wstring& title, int width, int height) {
  WNDCLASSW wc{};
  wc.lpfnWndProc = FlutterWindow::WndProc;
  wc.hInstance = GetModuleHandle(nullptr);
  wc.lpszClassName = kWindowClass;
  wc.hCursor = LoadCursor(nullptr, IDC_ARROW);
  RegisterClassW(&wc);

  hwnd_ = CreateWindowExW(
      0, kWindowClass, title.c_str(),
      WS_OVERLAPPEDWINDOW | WS_VISIBLE,
      CW_USEDEFAULT, CW_USEDEFAULT, width, height,
      nullptr, nullptr, wc.hInstance, this);
  if (!hwnd_) return false;

  RECT rc{};
  GetClientRect(hwnd_, &rc);
  flutter_controller_ = std::make_unique<flutter::FlutterViewController>(
      rc.right - rc.left, rc.bottom - rc.top, project_);
  if (!flutter_controller_->engine() || !flutter_controller_->view()) return false;

  RegisterPlugins(flutter_controller_->engine());
  SetParent(flutter_controller_->view()->GetNativeWindow(), hwnd_);
  MoveWindow(flutter_controller_->view()->GetNativeWindow(), 0, 0, rc.right - rc.left, rc.bottom - rc.top, TRUE);

  RegisterDesktopChannel();
  SetupTrayIcon();
  ShowWindow(hwnd_, SW_SHOWNORMAL);
  UpdateWindow(hwnd_);
  return true;
}

void FlutterWindow::Destroy() {
  RemoveTrayIcon();
  desktop_channel_.reset();
  flutter_controller_.reset();
  if (hwnd_) {
    DestroyWindow(hwnd_);
    hwnd_ = nullptr;
  }
}

void FlutterWindow::SetupTrayIcon() {
  nid_.cbSize = sizeof(nid_);
  nid_.hWnd = hwnd_;
  nid_.uID = 1;
  nid_.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
  nid_.uCallbackMessage = kTrayCallbackMsg;
  nid_.hIcon = LoadIcon(nullptr, IDI_APPLICATION);
  wcscpy_s(nid_.szTip, L"ZevBot Desktop");
  tray_added_ = Shell_NotifyIconW(NIM_ADD, &nid_) == TRUE;
}

void FlutterWindow::RemoveTrayIcon() {
  if (tray_added_) {
    Shell_NotifyIconW(NIM_DELETE, &nid_);
    tray_added_ = false;
  }
}

void FlutterWindow::RegisterDesktopChannel() {
  desktop_channel_ = std::make_unique<flutter::MethodChannel<flutter::EncodableValue>>(
      flutter_controller_->engine()->messenger(),
      "com.zevbot.app/desktop",
      &flutter::StandardMethodCodec::GetInstance());

  desktop_channel_->SetMethodCallHandler(
      [this](const flutter::MethodCall<flutter::EncodableValue>& call,
             std::unique_ptr<flutter::MethodResult<flutter::EncodableValue>> result) {
        const auto* args = std::get_if<flutter::EncodableMap>(call.arguments());
        if (call.method_name() == "setKeepFloatingAvatarOnClose") {
          if (args) {
            auto it = args->find(flutter::EncodableValue("enabled"));
            if (it != args->end()) {
              if (const auto* b = std::get_if<bool>(&it->second)) keep_floating_on_close_ = *b;
            }
          }
          result->Success(flutter::EncodableValue(true));
        } else if (call.method_name() == "enterFloatingAvatarMode") {
          EnterFloatingAvatarMode(0, 0, false);
          result->Success(flutter::EncodableValue(true));
        } else if (call.method_name() == "restoreMainWindow") {
          RestoreMainWindow();
          result->Success(flutter::EncodableValue(true));
        } else if (call.method_name() == "moveFloatingWindow") {
          double dx = 0, dy = 0;
          if (args) {
            auto ix = args->find(flutter::EncodableValue("dx"));
            auto iy = args->find(flutter::EncodableValue("dy"));
            if (ix != args->end()) if (const auto* v = std::get_if<double>(&ix->second)) dx = *v;
            if (iy != args->end()) if (const auto* v = std::get_if<double>(&iy->second)) dy = *v;
          }
          MoveFloatingWindow(static_cast<int>(dx), static_cast<int>(dy));
          result->Success(flutter::EncodableValue(true));
        } else if (call.method_name() == "setFloatingPopupExpanded") {
          bool exp = false;
          if (args) {
            auto it = args->find(flutter::EncodableValue("expanded"));
            if (it != args->end()) if (const auto* v = std::get_if<bool>(&it->second)) exp = *v;
          }
          SetFloatingPopupExpanded(exp);
          result->Success(flutter::EncodableValue(true));
        } else {
          result->NotImplemented();
        }
      });
}

void FlutterWindow::SaveAvatarPosition(int x, int y) {
  HKEY hkey = nullptr;
  if (RegCreateKeyExW(HKEY_CURRENT_USER, kRegKey, 0, nullptr, 0, KEY_WRITE, nullptr, &hkey, nullptr) == ERROR_SUCCESS) {
    DWORD dx = static_cast<DWORD>(x);
    DWORD dy = static_cast<DWORD>(y);
    RegSetValueExW(hkey, L"AvatarX", 0, REG_DWORD, reinterpret_cast<const BYTE*>(&dx), sizeof(dx));
    RegSetValueExW(hkey, L"AvatarY", 0, REG_DWORD, reinterpret_cast<const BYTE*>(&dy), sizeof(dy));
    RegCloseKey(hkey);
  }
}

bool FlutterWindow::LoadAvatarPosition(int& x, int& y) {
  HKEY hkey = nullptr;
  if (RegOpenKeyExW(HKEY_CURRENT_USER, kRegKey, 0, KEY_READ, &hkey) != ERROR_SUCCESS) return false;
  DWORD dx = 0, dy = 0, sz = sizeof(DWORD);
  bool ok = RegQueryValueExW(hkey, L"AvatarX", nullptr, nullptr, reinterpret_cast<BYTE*>(&dx), &sz) == ERROR_SUCCESS &&
            RegQueryValueExW(hkey, L"AvatarY", nullptr, nullptr, reinterpret_cast<BYTE*>(&dy), &sz) == ERROR_SUCCESS;
  RegCloseKey(hkey);
  if (ok) {
    x = static_cast<int>(dx);
    y = static_cast<int>(dy);
  }
  return ok;
}

void FlutterWindow::EnterFloatingAvatarMode(int x, int y, bool has_pos) {
  if (!is_floating_mode_) {
    GetWindowRect(hwnd_, &saved_main_rect_);
  }
  is_floating_mode_ = true;
  int tx = x, ty = y;
  if (!has_pos && !LoadAvatarPosition(tx, ty)) {
    tx = GetSystemMetrics(SM_CXSCREEN) - 96;
    ty = GetSystemMetrics(SM_CYSCREEN) - 130;
  }
  SetWindowLongW(hwnd_, GWL_STYLE, WS_POPUP | WS_VISIBLE);
  SetWindowLongW(hwnd_, GWL_EXSTYLE, WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED);
  SetLayeredWindowAttributes(hwnd_, 0, 255, LWA_ALPHA);
  SetWindowPos(hwnd_, HWND_TOPMOST, tx, ty, 76, 76, SWP_FRAMECHANGED | SWP_SHOWWINDOW);
  if (desktop_channel_) {
    desktop_channel_->InvokeMethod("onFloatingModeChanged", std::make_unique<flutter::EncodableValue>(true));
  }
}

void FlutterWindow::SetFloatingPopupExpanded(bool expanded) {
  if (!is_floating_mode_) return;
  RECT r{};
  GetWindowRect(hwnd_, &r);
  RECT work{};
  SystemParametersInfoW(SPI_GETWORKAREA, 0, &work, 0);
  int w = expanded ? 404 : 76;
  int h = expanded ? 626 : 76;
  int nx = r.right - w;
  int ny = r.bottom - h;
  if (nx < work.left + 8) nx = work.left + 8;
  if (ny < work.top + 8) ny = work.top + 8;
  if (nx + w > work.right - 8) nx = work.right - w - 8;
  if (ny + h > work.bottom - 8) ny = work.bottom - h - 8;
  SetWindowPos(hwnd_, HWND_TOPMOST, nx, ny, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
}

void FlutterWindow::MoveFloatingWindow(int dx, int dy) {
  if (!is_floating_mode_) return;
  RECT r{};
  GetWindowRect(hwnd_, &r);
  int nx = r.left + dx;
  int ny = r.top + dy;
  SetWindowPos(hwnd_, HWND_TOPMOST, nx, ny, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE);
  SaveAvatarPosition(nx, ny);
}

void FlutterWindow::RestoreMainWindow() {
  is_floating_mode_ = false;
  SetWindowLongW(hwnd_, GWL_STYLE, WS_OVERLAPPEDWINDOW | WS_VISIBLE);
  SetWindowLongW(hwnd_, GWL_EXSTYLE, 0);
  int w = saved_main_rect_.right - saved_main_rect_.left;
  int h = saved_main_rect_.bottom - saved_main_rect_.top;
  SetWindowPos(hwnd_, HWND_NOTOPMOST, saved_main_rect_.left, saved_main_rect_.top, w, h, SWP_FRAMECHANGED | SWP_SHOWWINDOW);
  SetForegroundWindow(hwnd_);
  if (desktop_channel_) {
    desktop_channel_->InvokeMethod("onFloatingModeChanged", std::make_unique<flutter::EncodableValue>(false));
  }
}

LRESULT CALLBACK FlutterWindow::WndProc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
  if (msg == WM_NCCREATE) {
    auto* cs = reinterpret_cast<CREATESTRUCT*>(lp);
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, reinterpret_cast<LONG_PTR>(cs->lpCreateParams));
  }
  auto* self = reinterpret_cast<FlutterWindow*>(GetWindowLongPtrW(hwnd, GWLP_USERDATA));
  if (self) return self->MessageHandler(hwnd, msg, wp, lp);
  return DefWindowProcW(hwnd, msg, wp, lp);
}

LRESULT FlutterWindow::MessageHandler(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
  if (flutter_controller_) {
    std::optional<LRESULT> res = flutter_controller_->HandleTopLevelWindowProc(hwnd, msg, wp, lp);
    if (res) return *res;
  }
  switch (msg) {
    case WM_SIZE:
      if (flutter_controller_ && flutter_controller_->view()) {
        RECT rc{};
        GetClientRect(hwnd, &rc);
        MoveWindow(flutter_controller_->view()->GetNativeWindow(), 0, 0, rc.right - rc.left, rc.bottom - rc.top, TRUE);
      }
      return 0;
    case WM_CLOSE:
      if (keep_floating_on_close_ && !is_floating_mode_) {
        EnterFloatingAvatarMode(0, 0, false);
        return 0;
      }
      PostQuitMessage(0);
      return 0;
    case kTrayCallbackMsg:
      if (lp == WM_LBUTTONUP || lp == WM_LBUTTONDBLCLK) {
        RestoreMainWindow();
      }
      return 0;
    case WM_DESTROY:
      PostQuitMessage(0);
      return 0;
  }
  return DefWindowProcW(hwnd, msg, wp, lp);
}
