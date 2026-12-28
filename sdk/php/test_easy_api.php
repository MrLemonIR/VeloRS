<?php
declare(strict_types=1);
require __DIR__ . '/Velors.php';
use Velors\Plugin\PluginBase;
use Velors\Player\Player;
use Velors\Event\Event;

final class FakePlugin extends PluginBase {
    public array $calls = [];
    public function hostCall(string $call, array $args = []): array {
        $this->calls[] = [$call, $args];
        return match($call) {
            'player.health' => ['health' => 18.5],
            'world.get_block' => ['block' => 'minecraft:stone'],
            'world.set_spawn' => ['queued' => false, 'cancelled' => true],
            'player.send_form' => ['form_id' => 1],
            default => ['queued' => true],
        };
    }
}
function check(bool $valid): void { if (!$valid) throw new RuntimeException('easy API assertion failed'); }
$p = new FakePlugin();
$player = new Player($p, ['name' => 'Steve', 'dimension' => 2]);
check($player->getWorld()->getBlock(1,64,3)['block']==='minecraft:stone');
check($p->getWorld()->setSpawn(1,64,2)['cancelled']===true);
$player->getInventory()->setItem(4,'minecraft:bread',3);
check($player->getHealth()===18.5);
check($player->sendForm('Menu','Choose',['OK'])===1);
check($p->calls[0]===['world.get_block',['x'=>1,'y'=>64,'z'=>3,'dimension'=>2]]);
check($p->calls[2]===['inventory.set_item',['player'=>'Steve','slot'=>4,'item'=>'minecraft:bread','count'=>3]]);
$e = new Event($p,'world.spawn_change',[]); $e->setCancelled();check($e->isCancelled());
check(class_exists('Velors\\PluginBase'));
check(is_a('Velors\\PluginBase', PluginBase::class, true));

echo "PHP easy API host mapping passed\n";
