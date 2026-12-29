<?php
declare(strict_types=1);

require __DIR__ . '/Velors.php';

use Velors\Attributes\Command as CommandAttribute;
use Velors\Attributes\On as OnAttribute;
use Velors\Command as LegacyCommand;
use Velors\On as LegacyOn;
use Velors\Plugin\PluginBase;

final class AttributeCompatibilityFixture extends PluginBase {
    #[LegacyOn('legacy.event')]
    #[OnAttribute('namespaced.event')]
    public function listen(): void {}

    #[LegacyCommand('legacy-command')]
    #[CommandAttribute('namespaced-command')]
    public function execute(): void {}
}

$scanner = new ReflectionMethod(PluginBase::class, 'scan');
$scanner->setAccessible(true);
[$listeners, $commands] = $scanner->invoke(new AttributeCompatibilityFixture());

$listenerNames = array_column($listeners, 'event');
$commandNames = array_column($commands, 'name');

if ($listenerNames !== ['legacy.event', 'namespaced.event']) {
    throw new RuntimeException('Legacy and namespaced event attributes were not both discovered.');
}

if ($commandNames !== ['legacy-command', 'namespaced-command']) {
    throw new RuntimeException('Legacy and namespaced command attributes were not both discovered.');
}

echo "PHP attribute namespace compatibility passed\n";
