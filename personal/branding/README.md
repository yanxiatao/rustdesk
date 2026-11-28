# RustDesk 个人版图标

`app-icon.svg` 是矢量母图。将画板等比导出为 1024×1024 的透明 PNG，即可更新 `app-icon.png`。Windows ICO 与 Android 旧版启动器图标使用该 PNG。按 16、24 和 32 像素预览时，检查 P 的镂空、鼠标指针与圆角底板。

Android 自适应图标使用 `android-foreground.svg` 作为透明前景，以 `#07514E` 填满背景层。前景沿用母图的两条路径，以 `(54, 54)` 为中心将其缩放至 70%，使符号落在圆形安全区内。转换为 Android `VectorDrawable` 时使用 108×108 的 viewport，将两条路径的 `d` 复制到 `android:pathData`，并为 P 路径设置 `android:fillType="evenOdd"`。单色层沿用相同的路径和缩放，两条路径均填充不透明白色，由启动器应用主题颜色。
