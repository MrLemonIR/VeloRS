# VeloRS PHP SDK

The PHP SDK is organized as a PSR-4 package. Each public class lives in its own file under `src/`, grouped by responsibility:

```text
sdk/php/
├── Velors.php                 # backwards-compatible bootstrap
├── autoload.php               # lightweight local PSR-4 autoloader
├── composer.json              # optional Composer package metadata
├── src/
│   ├── Attributes/             # On, Command
│   ├── Event/                  # Event
│   ├── Inventory/              # Inventory
│   ├── Logging/                # Logger
│   ├── Player/                 # Player
│   ├── Plugin/                 # PluginBase
│   ├── Scheduling/             # Scheduler
│   └── World/                  # World
├── test_attributes.php
├── test_easy_api.php
└── test_reentrant.php
```

## New plugin code

```php
require __DIR__ . '/Velors.php';

use Velors\Attributes\{On, Command};
use Velors\Plugin\PluginBase;
use Velors\Event\Event;
use Velors\Player\Player;
```

The `Velors.php` file is intentionally only a bootstrap. When the SDK is copied into a plugin, it belongs under `lib/velors/php-sdk/`; this leaves the plugin's own `src/` directory free for application classes. The bootstrap finds the SDK in `vendor/velors/php-sdk/`, `lib/velors/php-sdk/`, or the local source tree. `autoload.php` may also be required directly. Composer users can load the package through its PSR-4 metadata.

## Backward compatibility

The bootstrap keeps the original root-level names (`Velors\PluginBase`, `Velors\On`, `Velors\Player`, etc.) as lazy aliases to the new namespaced classes. Existing plugins therefore continue to load while new plugins should use the organized namespaces.

## Tests

```bash
php sdk/php/test_easy_api.php
php sdk/php/test_attributes.php
python3 scripts/test-php-reentrant.py
python3 scripts/test-plugin-scaffold.py
```
