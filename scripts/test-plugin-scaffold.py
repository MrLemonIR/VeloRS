#!/usr/bin/env python3
"""Smoke-test all starter layouts without requiring downloads or compilers."""
import importlib.util
import tempfile
import tomllib
import unittest
from pathlib import Path

module = importlib.util.spec_from_file_location("new_plugin", Path(__file__).with_name("new-plugin.py"))
scaffold = importlib.util.module_from_spec(module)
module.loader.exec_module(scaffold)


class ScaffoldTest(unittest.TestCase):
    def test_all_languages(self):
        expected = {"php": ("main.php", "Velors.php", "lib/velors/php-sdk/autoload.php",
                            "lib/velors/php-sdk/src/Plugin/PluginBase.php",
                            "lib/velors/php-sdk/src/Attributes/On.php",
                            "lib/velors/php-sdk/src/Attributes/Command.php",
                            "lib/velors/php-sdk/src/Player/Player.php",
                            "lib/velors/php-sdk/src/World/World.php",
                            "lib/velors/php-sdk/src/Inventory/Inventory.php",
                            "lib/velors/php-sdk/src/Event/Event.php",
                            "lib/velors/php-sdk/src/Logging/Logger.php",
                            "lib/velors/php-sdk/src/Scheduling/Scheduler.php"),
                    "python": ("main.py", "velors.py"),
                    "go": ("main.go", "sdk/go/velors.go"), "rust": ("src/lib.rs", "sdk/rust/src/lib.rs")}
        with tempfile.TemporaryDirectory() as temp:
            for lang, files in expected.items():
                plugin_id = f"demo-{lang}"
                folder = scaffold.create_plugin(plugin_id, lang, temp, "windows")
                manifest = tomllib.loads((folder / "velors-plugin.toml").read_text())
                self.assertEqual(manifest["id"], plugin_id)
                self.assertEqual(manifest["capabilities"], {"chat_send": True, "player_read": True})
                self.assertEqual(manifest["commands"][0]["permission"], f"{plugin_id}.use")
                self.assertTrue(all((folder / f).is_file() for f in files))
                self.assertTrue((folder / "README.md").is_file())
                if lang == "php":
                    self.assertTrue((folder / "lib/velors/php-sdk/src").is_dir())
                    self.assertFalse((folder / "src").exists())
                with self.assertRaises(FileExistsError):
                    scaffold.create_plugin(plugin_id, lang, temp, "linux")
            with self.assertRaises(ValueError):
                scaffold.create_plugin("../unsafe", "php", temp, "linux")

if __name__ == "__main__":
    unittest.main()
