#ifndef RUNNER_FLUTTER_WINDOW_H_
#define RUNNER_FLUTTER_WINDOW_H_

#include <flutter/dart_project.h>
#include <flutter/flutter_view_controller.h>
#include <flutter/method_channel.h>
#include <flutter/standard_method_codec.h>
#include <windows.h>
#include <shellapi.h>

#include <memory>

class FlutterWindow {
 public:
  explicit FlutterWindow(const flutter::DartProject& project);
  ~FlutterWindow();

  bool Create(const std::wstring& title, int width, int height);
  void Destroy();
  HWND handle() const { return hwnd_; }

  void EnterFloatingAvatarMode(int x, int y, bool has_pos);
  void RestoreMainWindow();
  void MoveFloatingWindow(int dx, int dy);
  void SetFloatingPopupExpanded(bool expanded);

 private:
  static LRESULT CALLBACK WndProc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp);
  LRESULT MessageHandler(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp);
  void SetupTrayIcon();
  void RemoveTrayIcon();
  void RegisterDesktopChannel();
  void SaveAvatarPosition(int x, int y);
  bool LoadAvatarPosition(int& x, int& y);

  flutter::DartProject project_;
  std::unique_ptr<flutter::FlutterViewController> flutter_controller_;
  std::unique_ptr<flutter::MethodChannel<flutter::EncodableValue>> desktop_channel_;
  HWND hwnd_ = nullptr;
  NOTIFYICONDATAW nid_{};
  bool tray_added_ = false;
  bool keep_floating_on_close_ = true;
  bool is_floating_mode_ = false;
  RECT saved_main_rect_{120, 90, 1280, 860};
};

#endif  // RUNNER_FLUTTER_WINDOW_H_
