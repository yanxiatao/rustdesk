import 'package:flutter/material.dart';

Future<List<String>?> showPersonalDeviceFields(
    BuildContext context, String title, List<(String, String)> fields) {
  final values = fields.map((field) => field.$2).toList();
  return showDialog<List<String>>(
    context: context,
    builder: (context) => AlertDialog(
      title: Text(title),
      content: SizedBox(
        width: 460,
        child: SingleChildScrollView(
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              for (var i = 0; i < fields.length; i++)
                TextFormField(
                  initialValue: fields[i].$2,
                  decoration: InputDecoration(labelText: fields[i].$1),
                  autocorrect: false,
                  onChanged: (value) => values[i] = value,
                ),
            ],
          ),
        ),
      ),
      actions: [
        TextButton(
            onPressed: () => Navigator.pop(context), child: const Text('取消')),
        FilledButton(
            onPressed: () => Navigator.pop(
                context, values.map((value) => value.trim()).toList()),
            child: const Text('确定')),
      ],
    ),
  );
}
