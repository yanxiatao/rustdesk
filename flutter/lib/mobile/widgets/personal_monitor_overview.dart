import 'dart:math' as math;

import 'package:flutter/material.dart';

class PersonalMonitorOverview extends StatelessWidget {
  const PersonalMonitorOverview({
    super.key,
    required this.displays,
    required this.currentDisplay,
    required this.onSelected,
  });

  final List<Rect> displays;
  final int currentDisplay;
  final ValueChanged<int> onSelected;

  @override
  Widget build(BuildContext context) {
    final positioned = [
      for (final (index, rect) in displays.indexed)
        if (rect.isFinite && !rect.isEmpty) (index, rect),
    ];
    return Column(
      mainAxisSize: MainAxisSize.min,
      children: [
        if (positioned.isNotEmpty)
          SizedBox(
            width: 320,
            height: 100,
            child: LayoutBuilder(builder: (context, constraints) {
              final desktop = positioned
                  .map((display) => display.$2)
                  .reduce((left, right) => left.expandToInclude(right));
              final scale = math.min(constraints.maxWidth / desktop.width,
                  constraints.maxHeight / desktop.height);
              return Center(
                child: SizedBox(
                  width: desktop.width * scale,
                  height: desktop.height * scale,
                  child: Stack(
                    children: [
                      for (final (index, rect) in positioned)
                        Positioned(
                          left: (rect.left - desktop.left) * scale,
                          top: (rect.top - desktop.top) * scale,
                          width: rect.width * scale,
                          height: rect.height * scale,
                          child: _screen(context, index),
                        ),
                    ],
                  ),
                ),
              );
            }),
          ),
        Padding(
          padding: const EdgeInsets.only(top: 6),
          child: Wrap(
            alignment: WrapAlignment.center,
            spacing: 6,
            children: [
              for (final (index, rect) in displays.indexed)
                ChoiceChip(
                  label: Text(!rect.isFinite || rect.isEmpty
                      ? '屏幕 ${index + 1}'
                      : '屏幕 ${index + 1} · ${rect.width.toInt()}×${rect.height.toInt()}'),
                  selected: index == currentDisplay,
                  onSelected: (selected) {
                    if (selected) onSelected(index);
                  },
                ),
            ],
          ),
        ),
      ],
    );
  }

  Widget _screen(BuildContext context, int index) {
    final colors = Theme.of(context).colorScheme;
    final selected = index == currentDisplay;
    return Semantics(
      key: ValueKey('screen-map-$index'),
      label: '屏幕 ${index + 1}',
      selected: selected,
      button: true,
      excludeSemantics: true,
      onTap: () => onSelected(index),
      child: Padding(
        padding: const EdgeInsets.all(1),
        child: Material(
          color: selected ? colors.primaryContainer : colors.surfaceContainer,
          shape: RoundedRectangleBorder(
            borderRadius: BorderRadius.circular(5),
            side: BorderSide(
                color: selected ? colors.primary : colors.outlineVariant),
          ),
          clipBehavior: Clip.antiAlias,
          child: InkWell(
            onTap: () => onSelected(index),
            child: Center(
              child: FittedBox(
                fit: BoxFit.scaleDown,
                child: Text('${index + 1}',
                    style: TextStyle(
                        color: selected
                            ? colors.onPrimaryContainer
                            : colors.onSurface)),
              ),
            ),
          ),
        ),
      ),
    );
  }
}
